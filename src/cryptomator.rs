//! Coffres Cryptomator : déverrouillage et verrouillage avec Cryptomator CLI, sous
//! Linux (FUSE) et Windows (WinFsp).
//!
//! Arbora ne chiffre rien lui-même. Il lance `cryptomator-cli unlock`, qui monte le
//! coffre déchiffré dans un dossier, puis il ouvre ce dossier. Pour verrouiller, il
//! demande à Cryptomator CLI de s'arrêter proprement (Ctrl+C), comme dans un terminal.
//! Le mot de passe passe par l'entrée standard du processus : il n'apparaît ni dans
//! la ligne de commande ni sur le disque.
//!
//! Cryptomator CLI peut être installé par Arbora lui-même (`install`) : dernière version
//! prise sur GitHub, décompressée dans le dossier de l'utilisateur, sans droits
//! d'administrateur. Sous Windows, WinFsp est installé avec winget s'il manque.
//!
//! Les coffres ouverts sont retenus dans une liste commune (Mutex). Sous Linux, chaque
//! fenêtre d'Arbora est un processus à part : les coffres ouverts par une autre fenêtre,
//! ou restés ouverts après un arrêt brutal, sont retrouvés d'après les processus
//! Cryptomator CLI en cours (`rescan`).
//!
//! Arbora — créé par Roberto Segalla (RSE).

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Fichier qui signale un coffre (format 8, Cryptomator 1.6 et suivants)
const CONFIG: &str = "vault.cryptomator";
/// Ligne écrite par Cryptomator CLI quand le coffre est monté
const SUCCESS: &str = "Unlocked and mounted";
/// Délai maximal du déverrouillage (démarrage de Java et calcul de la clé)
const UNLOCK_TIMEOUT: Duration = Duration::from_secs(90);
/// Délai laissé à Cryptomator CLI pour se démonter proprement
const LOCK_TIMEOUT: Duration = Duration::from_secs(10);
/// Dernière version de Cryptomator CLI (API de GitHub)
const RELEASES: &str = "https://api.github.com/repos/cryptomator/cli/releases/latest";

/// Un coffre ouvert
struct Open {
    /// Dossier chiffré (celui qui contient vault.cryptomator)
    vault: PathBuf,
    /// Dossier où le contenu déchiffré est monté
    mount: PathBuf,
    pid: u32,
    /// Absent pour un coffre ouvert par une autre fenêtre d'Arbora, ou resté ouvert
    /// après un arrêt brutal (Linux)
    child: Option<Child>,
}

fn open_list() -> MutexGuard<'static, Vec<Open>> {
    static L: OnceLock<Mutex<Vec<Open>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Linux (FUSE) et Windows (WinFsp)
pub fn supported() -> bool {
    cfg!(any(target_os = "linux", windows))
}

/// Ce dossier est-il un coffre Cryptomator ?
pub fn is_vault(dir: &Path) -> bool {
    supported() && dir.join(CONFIG).is_file()
}

/// Nom affiché d'un coffre : celui de son dossier
pub fn vault_name(vault: &Path) -> String {
    vault.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| t!("Coffre").to_string())
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Dossier qui reçoit les coffres ouverts : ~/.local/share/arbora/coffres sous Linux,
/// %LOCALAPPDATA%\arbora\coffres sous Windows (jamais dans le profil itinérant)
pub fn mount_root() -> PathBuf {
    let base = if cfg!(windows) { dirs::data_local_dir() } else { dirs::data_dir() };
    base.unwrap_or_else(|| home().join(".local/share")).join(crate::desktop::APP_DIR).join("coffres")
}

/// Dossier où Arbora installe Cryptomator CLI : ~/.local/opt sous Linux,
/// %LOCALAPPDATA%\Programs sous Windows (pas besoin d'être administrateur)
pub fn install_root() -> PathBuf {
    if cfg!(windows) {
        dirs::data_local_dir().unwrap_or_else(home).join("Programs")
    } else {
        home().join(".local/opt")
    }
}

/// Programme à lancer pour un outil du système, sans fenêtre de console sous Windows
fn command(prog: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(prog);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// Cryptomator CLI : cherché à chaque déverrouillage, pour qu'une installation faite
/// pendant qu'Arbora tourne soit vue tout de suite (quelques appels système)
pub fn bin() -> Option<PathBuf> {
    let root = install_root();
    let exe = if cfg!(windows) { "cryptomator-cli.exe" } else { "cryptomator-cli" };
    let mut c: Vec<PathBuf> = vec![
        // Archive de GitHub décompressée par Arbora (ou à la main au même endroit)
        root.join("cryptomator-cli").join("bin").join(exe),
        root.join("cryptomator-cli").join(exe),
    ];
    if !cfg!(windows) {
        c.push(home().join("Applications/cryptomator-cli/bin/cryptomator-cli"));
        c.push(home().join(".local/bin/cryptomator-cli"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        c.extend(std::env::split_paths(&path).map(|d| d.join(exe)));
    }
    if !cfg!(windows) {
        c.push(PathBuf::from("/opt/cryptomator-cli/bin/cryptomator-cli"));
        c.push(PathBuf::from("/home/linuxbrew/.linuxbrew/bin/cryptomator-cli"));
    }
    c.into_iter().find(|p| p.is_file())
}

pub fn available() -> bool {
    bin().is_some()
}

/// WinFsp (pilote de système de fichiers de Windows) est-il installé ?
pub fn winfsp_installed() -> bool {
    if !cfg!(windows) {
        return true;
    }
    let dirs: Vec<PathBuf> = ["ProgramFiles(x86)", "ProgramFiles"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain([PathBuf::from(r"C:\Program Files (x86)")])
        .collect();
    dirs.iter().any(|d| d.join(r"WinFsp\bin\winfsp-x64.dll").is_file())
}

/// Tout ce qu'il faut est-il en place (Cryptomator CLI, et WinFsp sous Windows) ?
pub fn ready() -> bool {
    available() && winfsp_installed()
}

/// Efface un mot de passe de la mémoire avant de le libérer
pub fn wipe(s: String) {
    let mut b = s.into_bytes();
    for x in b.iter_mut() {
        // Écriture volatile : le compilateur ne peut pas la supprimer
        unsafe { std::ptr::write_volatile(x, 0) };
    }
    drop(b);
}

/// Dossier de montage d'un coffre ouvert, s'il l'est
pub fn mount_of(vault: &Path) -> Option<PathBuf> {
    open_list().iter().find(|o| o.vault == vault).map(|o| o.mount.clone())
}

/// Coffres ouverts : (nom, dossier de montage)
pub fn unlocked() -> Vec<(String, PathBuf)> {
    open_list().iter().map(|o| (vault_name(&o.vault), o.mount.clone())).collect()
}

/// Coffre dont `mount` est le dossier de montage
pub fn vault_of_mount(mount: &Path) -> Option<PathBuf> {
    open_list().iter().find(|o| o.mount == mount).map(|o| o.vault.clone())
}

/// Le dossier est-il un montage actif ? Linux : liste des montages. Windows : Arbora
/// retire le dossier vide avant de monter, il n'existe donc que monté.
fn is_mounted(p: &Path) -> bool {
    if cfg!(windows) {
        p.exists()
    } else {
        crate::sharepoint::is_mounted(p)
    }
}

/// Dossier de montage libre pour ce coffre : son nom, ou son nom suivi d'un numéro
/// si un autre coffre du même nom est déjà ouvert
fn free_mount_point(vault: &Path) -> PathBuf {
    let root = mount_root();
    let base = crate::sharepoint::clean_name(&vault_name(vault));
    let base = if base.is_empty() { "coffre".to_string() } else { base };
    let list = open_list();
    let mut i = 1;
    loop {
        let name = if i == 1 { base.clone() } else { format!("{base} {i}") };
        let p = root.join(&name);
        if !list.iter().any(|o| o.mount == p) && !is_mounted_strict(&p) {
            return p;
        }
        i += 1;
    }
}

/// Montage actif, sans confondre sous Windows un dossier vide laissé là
fn is_mounted_strict(p: &Path) -> bool {
    if cfg!(windows) {
        p.exists() && std::fs::remove_dir(p).is_err()
    } else {
        crate::sharepoint::is_mounted(p)
    }
}

/// Prépare le dossier de montage. Linux (FUSE) : un dossier vide qui existe.
/// Windows (WinFsp) : un dossier qui n'existe pas encore, dans un dossier qui existe.
fn prepare_mount_point(mp: &Path) -> Result<(), String> {
    let parent = mp.parent().unwrap_or(mp);
    std::fs::create_dir_all(parent).map_err(|e| tf!("Impossible de créer le dossier {} : {}", parent.display(), e))?;
    if cfg!(windows) {
        if mp.exists() && std::fs::remove_dir(mp).is_err() {
            return Err(tf!("Le dossier {} n'est pas vide.", mp.display()));
        }
        return Ok(());
    }
    std::fs::create_dir_all(mp).map_err(|e| tf!("Impossible de créer le dossier {} : {}", mp.display(), e))?;
    if std::fs::read_dir(mp).map(|mut r| r.next().is_some()).unwrap_or(false) {
        return Err(tf!("Le dossier {} n'est pas vide.", mp.display()));
    }
    Ok(())
}

/// Dernières lignes utiles d'une sortie
fn last_lines(lines: &[String], n: usize) -> String {
    let v: Vec<&str> = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    v[v.len().saturating_sub(n)..].join("\n")
}

/// Messages de Cryptomator CLI traduits en conseils
fn friendly(lines: &[String]) -> String {
    let all = lines.join("\n").to_lowercase();
    if all.contains("invalidpassphrase") || all.contains("invalid passphrase") || all.contains("wrong password") || all.contains("incorrect password") {
        t!("Mot de passe incorrect.").to_string()
    } else if all.contains("unsupportedvaultformat") || all.contains("unsupported vault format") {
        t!("Format de coffre trop ancien : ouvrez-le une fois avec l'application Cryptomator pour le mettre à jour.").to_string()
    } else if all.contains("winfsp") && (all.contains("not found") || all.contains("unable to load") || all.contains("not installed")) {
        t!("WinFsp manque sur cet ordinateur : rouvrez le coffre, Arbora propose de l'installer.").to_string()
    } else if all.contains("fuse") && (all.contains("not found") || all.contains("no such file") || all.contains("unable to load")) {
        t!("FUSE manque sur cet ordinateur : installez le paquet fuse3.").to_string()
    } else {
        let msg = last_lines(lines, 4);
        if msg.is_empty() {
            t!("Cryptomator CLI s'est arrêté sans message.").to_string()
        } else {
            msg
        }
    }
}

// ---------------------------------------------------------------- montage

/// Noms complets des façons de monter que propose Cryptomator CLI (« list-mounters »)
fn mounter_names(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_'))
        .filter(|w| w.starts_with("org.cryptomator.") && w.len() > "org.cryptomator.".len())
        .map(|w| w.trim_end_matches('.').to_string())
        .collect()
}

/// Façon de monter préférée parmi celles proposées. Linux : FUSE. Windows : WinFsp en
/// disque local, puis en disque réseau. Jamais WebDAV, qui ne monte rien tout seul.
fn pick_mounter(names: &[String]) -> Option<String> {
    let order: &[&str] = if cfg!(windows) {
        &["WinFspMountProvider", "WinFspNetworkMountProvider", "WinFsp", "Dokany"]
    } else {
        &["LinuxFuseMountProvider", "Fuse"]
    };
    order.iter().find_map(|want| names.iter().find(|n| n.rsplit('.').next().is_some_and(|last| last.contains(want))).cloned())
}

/// Façon de monter à donner à Cryptomator CLI, demandée une fois par programme
fn mounter(prog: &Path) -> String {
    static CACHE: OnceLock<Mutex<Option<(PathBuf, String)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if let Some((p, m)) = cache.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if p == prog {
            return m.clone();
        }
    }
    let out = command(prog).arg("list-mounters").stdin(Stdio::null()).output();
    let text = out.map(|o| format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))).unwrap_or_default();
    // Valeur connue si la liste n'a rien donné d'utile
    let m = pick_mounter(&mounter_names(&text)).unwrap_or_else(|| {
        if cfg!(windows) {
            "org.cryptomator.frontend.fuse.mount.WinFspMountProvider".to_string()
        } else {
            "org.cryptomator.frontend.fuse.mount.LinuxFuseMountProvider".to_string()
        }
    });
    *cache.lock().unwrap_or_else(|e| e.into_inner()) = Some((prog.to_path_buf(), m.clone()));
    m
}

/// Déverrouille le coffre et attend qu'il soit monté. Bloquant : à appeler dans un fil.
/// Rend le dossier de montage.
pub fn unlock(vault: &Path, password: String) -> Result<PathBuf, String> {
    if let Some(mp) = mount_of(vault) {
        wipe(password);
        return Ok(mp);
    }
    let Some(prog) = bin() else {
        wipe(password);
        return Err(t!("Cryptomator CLI n'est pas installé.").to_string());
    };
    if !winfsp_installed() {
        wipe(password);
        return Err(t!("WinFsp manque sur cet ordinateur : rouvrez le coffre, Arbora propose de l'installer.").to_string());
    }
    let mp = free_mount_point(vault);
    if let Err(e) = prepare_mount_point(&mp) {
        wipe(password);
        return Err(e);
    }
    let how = mounter(&prog);

    let spawned = command(&prog)
        .arg("unlock")
        .arg("--password:stdin")
        .arg(format!("--mounter={how}"))
        .arg(format!("--mountPoint={}", mp.display()))
        .arg(vault)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            wipe(password);
            return Err(tf!("Impossible de lancer {} : {}", prog.display(), e));
        }
    };

    // Le mot de passe, puis l'entrée fermée : Cryptomator CLI lit une ligne
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(password.as_bytes());
        let _ = stdin.write_all(b"\n");
    }
    wipe(password);

    // Les deux sorties sont lues jusqu'au bout, même après le montage : un tuyau
    // plein bloquerait Cryptomator CLI, et le coffre avec lui
    let (tx, rx) = mpsc::channel::<String>();
    if let Some(out) = child.stdout.take() {
        spawn_reader(out, tx.clone());
    }
    if let Some(err) = child.stderr.take() {
        spawn_reader(err, tx);
    }

    let start = Instant::now();
    let mut lines: Vec<String> = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => {
                let ok = line.contains(SUCCESS);
                lines.push(line);
                if ok {
                    break;
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            // Sorties fermées : on attend sans tourner à vide
            Err(mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(200)),
        }
        if is_mounted(&mp) {
            break;
        }
        if let Ok(Some(_)) = child.try_wait() {
            // Arrêté avant le montage : les derniers messages expliquent pourquoi
            while let Ok(l) = rx.recv_timeout(Duration::from_millis(100)) {
                lines.push(l);
            }
            let _ = std::fs::remove_dir(&mp);
            return Err(friendly(&lines));
        }
        if start.elapsed() > UNLOCK_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir(&mp);
            return Err(t!("Le coffre ne s'est pas ouvert à temps.").to_string());
        }
    }
    let pid = child.id();
    let mut list = open_list();
    // `rescan` a pu le voir passer entre-temps : une seule entrée par montage
    list.retain(|o| o.mount != mp);
    list.push(Open { vault: vault.to_path_buf(), mount: mp.clone(), pid, child: Some(child) });
    drop(list);
    Ok(mp)
}

fn spawn_reader(r: impl Read + Send + 'static, tx: Sender<String>) {
    std::thread::spawn(move || {
        for line in BufReader::new(r).lines().map_while(Result::ok) {
            // Plus personne n'écoute après le montage : on continue à vider le tuyau
            let _ = tx.send(line);
        }
    });
}

/// Le processus tourne-t-il encore ?
fn alive(o: &mut Open) -> bool {
    match o.child.as_mut() {
        Some(c) => matches!(c.try_wait(), Ok(None)),
        None => Path::new(&format!("/proc/{}", o.pid)).exists(),
    }
}

/// Demande à Cryptomator CLI de s'arrêter proprement, comme Ctrl+C dans un terminal :
/// il démonte le coffre puis se termine
fn interrupt(pid: u32) {
    #[cfg(windows)]
    win::ctrl_c(pid);
    #[cfg(not(windows))]
    let _ = Command::new("kill").arg("-INT").arg(pid.to_string()).stderr(Stdio::null()).status();
}

/// Arrêt immédiat, quand l'arrêt propre n'a pas abouti
fn kill_now(o: &mut Open) {
    match o.child.as_mut() {
        Some(c) => {
            let _ = c.kill();
        }
        None => {
            let _ = Command::new("kill").arg("-KILL").arg(o.pid.to_string()).stderr(Stdio::null()).status();
        }
    }
}

/// Verrouille le coffre monté dans `mount`. `force` : même si des fichiers sont encore
/// ouverts (un document ouvert ne pourra plus être enregistré).
pub fn lock(mount: &Path, force: bool) -> Result<(), String> {
    let known = open_list().iter().any(|o| o.mount == mount);
    if !known {
        // Inconnu : peut-être un montage resté après un arrêt brutal (Linux)
        if !cfg!(windows) && is_mounted(mount) {
            crate::sharepoint::unmount(mount, force)?;
        }
        let _ = std::fs::remove_dir(mount);
        return Ok(());
    }
    // Linux : démontage d'abord, il échoue proprement si un fichier est encore ouvert
    if !cfg!(windows) && is_mounted(mount) {
        crate::sharepoint::unmount(mount, force)?;
    }
    let taken = {
        let mut l = open_list();
        l.iter().position(|o| o.mount == mount).map(|p| l.remove(p))
    };
    let Some(mut o) = taken else { return Ok(()) };
    interrupt(o.pid);
    let start = Instant::now();
    while alive(&mut o) && start.elapsed() < LOCK_TIMEOUT {
        std::thread::sleep(Duration::from_millis(100));
    }
    if alive(&mut o) {
        if !force && cfg!(windows) {
            // Windows : le démontage propre attend des fichiers encore ouverts
            open_list().push(o);
            return Err(t!("Des fichiers de ce coffre sont encore ouverts. Fermez-les, puis réessayez, ou forcez le verrouillage.").to_string());
        }
        kill_now(&mut o);
    }
    if let Some(mut c) = o.child.take() {
        let _ = c.wait();
    }
    let _ = std::fs::remove_dir(mount);
    Ok(())
}

/// À la fermeture d'Arbora : tous les coffres sont verrouillés. Un coffre dont un
/// fichier est encore ouvert est fermé quand même, pour ne pas le laisser ouvert.
pub fn lock_all() {
    // Les coffres de cette fenêtre, et ceux dont l'Arbora d'origine n'existe plus ;
    // pas ceux qu'une autre fenêtre encore ouverte utilise
    let mounts: Vec<PathBuf> = open_list().iter().filter(|o| o.child.is_some() || !parent_is_arbora(o.pid)).map(|o| o.mount.clone()).collect();
    for m in mounts {
        if lock(&m, false).is_err() {
            let _ = lock(&m, true);
        }
    }
}

/// Le processus parent de `pid` est-il un Arbora encore en marche ? (Linux)
fn parent_is_arbora(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return false };
    // « pid (nom) état ppid … » : le nom peut contenir des espaces, on part de « ) »
    let ppid = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1)).and_then(|s| s.parse::<u32>().ok());
    ppid.and_then(|p| std::fs::read_to_string(format!("/proc/{p}/comm")).ok()).is_some_and(|c| c.trim() == "arbora")
}

/// Coffres ouverts par une autre fenêtre d'Arbora ou restés ouverts après un arrêt
/// brutal, retrouvés d'après la ligne de commande des processus Cryptomator CLI.
/// Ceux qui ont disparu entre-temps sont retirés. Quelques millisecondes : appelé
/// au démarrage, avant de demander un mot de passe et dans le fil de la barre latérale.
/// Linux seulement (sous Windows, la liste ne connaît que les coffres de la fenêtre).
pub fn rescan() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let root = mount_root();
    let Ok(dir) = std::fs::read_dir("/proc") else { return };
    let mut found = Vec::new();
    for e in dir.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        let Ok(raw) = std::fs::read(e.path().join("cmdline")) else { continue };
        if let Some((vault, mount)) = parse_cmdline(&raw, &root) {
            found.push(Open { vault, mount, pid, child: None });
        }
    }
    let mut list = open_list();
    list.retain(|x| x.child.is_some() || found.iter().any(|f| f.pid == x.pid));
    for o in found {
        if !list.iter().any(|x| x.mount == o.mount) {
            list.push(o);
        }
    }
}

/// Ligne de commande d'un processus (arguments séparés par des zéros) : coffre et
/// dossier de montage s'il s'agit d'un `cryptomator-cli unlock` monté sous `root`
fn parse_cmdline(raw: &[u8], root: &Path) -> Option<(PathBuf, PathBuf)> {
    let args: Vec<String> = raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    if !args.iter().any(|a| a == "unlock") || !args.iter().any(|a| a.contains("cryptomator")) {
        return None;
    }
    let mount = args.iter().find_map(|a| a.strip_prefix("--mountPoint=")).map(PathBuf::from)?;
    if !mount.starts_with(root) {
        return None;
    }
    let vault = PathBuf::from(args.last()?);
    (vault.is_absolute() && vault != mount).then_some((vault, mount))
}

// ---------------------------------------------------------------- installation

/// Archive de la dernière version pour cet ordinateur : (version, adresse, taille)
fn latest_asset(json: &str) -> Result<(String, String, u64), String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| t!("Réponse de GitHub illisible.").to_string())?;
    let tag = v["tag_name"].as_str().unwrap_or("").to_string();
    let suffix = asset_suffix().ok_or_else(|| t!("Cryptomator CLI n'existe pas pour ce type d'ordinateur.").to_string())?;
    let assets = v["assets"].as_array().cloned().unwrap_or_default();
    let a = assets
        .iter()
        .find(|a| a["name"].as_str().is_some_and(|n| n.ends_with(suffix)))
        .ok_or_else(|| t!("Cryptomator CLI n'existe pas pour ce type d'ordinateur.").to_string())?;
    let url = a["browser_download_url"].as_str().unwrap_or("").to_string();
    // Seules les adresses de GitHub sont acceptées
    if !url.starts_with("https://github.com/cryptomator/cli/releases/download/") {
        return Err(t!("Réponse de GitHub illisible.").to_string());
    }
    Ok((tag, url, a["size"].as_u64().unwrap_or(0)))
}

/// Fin du nom de l'archive pour ce système et ce processeur
fn asset_suffix() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("-linux-x64.zip"),
        ("linux", "aarch64") => Some("-linux-aarch64.zip"),
        ("windows", "x86_64") => Some("-win-x64.zip"),
        _ => None,
    }
}

/// Lance curl (présent sous Linux et dans Windows 10 et 11) et attend la fin
fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let out = command("curl")
        .args(["-fsSL", "--retry", "2", "--connect-timeout", "20"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| tf!("Impossible de lancer {} : {}", "curl", e))?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { t!("Pas de connexion à GitHub.").to_string() } else { err })
    }
}

/// Télécharge et installe la dernière version de Cryptomator CLI, puis WinFsp sous
/// Windows s'il manque. `tx` reçoit l'étape en cours. Bloquant : à appeler dans un fil.
pub fn install(tx: Sender<String>) -> Result<PathBuf, String> {
    let root = install_root();
    std::fs::create_dir_all(&root).map_err(|e| tf!("Impossible de créer le dossier {} : {}", root.display(), e))?;

    if bin().is_none() {
        let _ = tx.send(t!("Recherche de la dernière version…").to_string());
        let json = curl(&["-H", "Accept: application/vnd.github+json", RELEASES])?;
        let (tag, url, size) = latest_asset(&String::from_utf8_lossy(&json))?;

        // Téléchargement à côté du dossier final, pour que le renommage soit immédiat
        let zip = root.join(format!(".cryptomator-cli-{}.zip", std::process::id()));
        let mut child = command("curl")
            .args(["-fsSL", "--retry", "2", "--connect-timeout", "20", "-o"])
            .arg(&zip)
            .arg(&url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| tf!("Impossible de lancer {} : {}", "curl", e))?;
        let mb = |b: u64| (b as f64 / 1_048_576.0).round() as u64;
        let status = loop {
            if let Ok(Some(s)) = child.try_wait() {
                break s;
            }
            let got = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
            let _ = tx.send(tf!("Téléchargement de Cryptomator CLI {} : {} / {} Mo", tag, mb(got), mb(size)));
            std::thread::sleep(Duration::from_millis(300));
        };
        let got = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);
        if !status.success() || (size > 0 && got != size) {
            let _ = std::fs::remove_file(&zip);
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                let _ = e.read_to_string(&mut err);
            }
            return Err(if err.trim().is_empty() { t!("Le téléchargement a échoué.").to_string() } else { err.trim().to_string() });
        }

        let _ = tx.send(t!("Installation…").to_string());
        let r = unpack(&zip, &root);
        let _ = std::fs::remove_file(&zip);
        r?;
    }

    if !winfsp_installed() {
        let _ = tx.send(t!("Installation de WinFsp (acceptez la demande de Windows)…").to_string());
        install_winfsp()?;
    }
    bin().ok_or_else(|| t!("Cryptomator CLI n'est pas installé.").to_string())
}

/// Décompresse l'archive (un dossier « cryptomator-cli ») et remplace l'ancienne version
fn unpack(zip: &Path, root: &Path) -> Result<(), String> {
    let tmp = root.join(format!(".cryptomator-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let r = (|| {
        let f = std::fs::File::open(zip).map_err(|e| e.to_string())?;
        let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
        z.extract(&tmp).map_err(|e| e.to_string())?;
        let inner = tmp.join("cryptomator-cli");
        if !inner.is_dir() {
            return Err(t!("Archive de Cryptomator CLI inattendue.").to_string());
        }
        make_executable(&inner);
        let dest = root.join("cryptomator-cli");
        if dest.exists() {
            std::fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&inner, &dest).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

/// Linux : droits d'exécution du lanceur et de Java, au cas où l'archive ne les
/// aurait pas gardés
fn make_executable(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut todo = vec![dir.join("bin")];
        todo.push(dir.join("lib/runtime/bin"));
        let mut files: Vec<PathBuf> = todo.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().map(|e| e.path()).collect();
        files.push(dir.join("lib/runtime/lib/jspawnhelper"));
        for f in files.into_iter().filter(|f| f.is_file()) {
            if let Ok(m) = std::fs::metadata(&f) {
                let mut p = m.permissions();
                p.set_mode(p.mode() | 0o755);
                let _ = std::fs::set_permissions(&f, p);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Windows : WinFsp avec winget (Windows demande l'autorisation d'installer)
fn install_winfsp() -> Result<(), String> {
    let out = command("winget")
        .args(["install", "--id", "WinFsp.WinFsp", "-e", "--silent", "--accept-package-agreements", "--accept-source-agreements"])
        .stdin(Stdio::null())
        .output()
        .map_err(|_| t!("Installez WinFsp depuis winfsp.dev, puis rouvrez le coffre.").to_string())?;
    if winfsp_installed() {
        return Ok(());
    }
    let msg = last_lines(&String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect::<Vec<_>>(), 2);
    Err(if msg.is_empty() {
        t!("Installez WinFsp depuis winfsp.dev, puis rouvrez le coffre.").to_string()
    } else {
        format!("{msg}\n{}", t!("Installez WinFsp depuis winfsp.dev, puis rouvrez le coffre."))
    })
}

// ---------------------------------------------------------------- Windows

/// Ctrl+C envoyé à un programme en mode console qui tourne sans fenêtre : Arbora
/// s'attache un instant à sa console, envoie l'événement, puis s'en détache.
#[cfg(windows)]
mod win {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(pid: u32) -> i32;
        fn FreeConsole() -> i32;
        fn GenerateConsoleCtrlEvent(event: u32, group: u32) -> i32;
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }
    const CTRL_C_EVENT: u32 = 0;

    pub fn ctrl_c(pid: u32) {
        // Une seule console à la fois pour tout Arbora
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            FreeConsole();
            if AttachConsole(pid) == 0 {
                return;
            }
            // Arbora ignore lui-même ce Ctrl+C
            SetConsoleCtrlHandler(None, 1);
            GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0);
            // Le temps que l'événement parte avant de quitter la console
            std::thread::sleep(std::time::Duration::from_millis(100));
            FreeConsole();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ligne_de_commande() {
        let root = Path::new("/h/.local/share/arbora/coffres");
        let raw = b"/h/.local/opt/cryptomator-cli/bin/cryptomator-cli\0unlock\0--password:stdin\0--mounter=x\0--mountPoint=/h/.local/share/arbora/coffres/Perso\0/h/Documents/Perso\0";
        assert_eq!(
            parse_cmdline(raw, root),
            Some((PathBuf::from("/h/Documents/Perso"), PathBuf::from("/h/.local/share/arbora/coffres/Perso")))
        );
        // Coffre monté ailleurs que dans le dossier d'Arbora : pas à nous
        let raw = b"cryptomator-cli\0unlock\0--mountPoint=/mnt/x\0/h/v\0";
        assert_eq!(parse_cmdline(raw, root), None);
        // Autre programme
        assert_eq!(parse_cmdline(b"bash\0-c\0ls\0", root), None);
    }

    #[test]
    fn messages() {
        let l = vec!["[main] ERROR o.c.cli.Unlock - org.cryptomator.cryptolib.api.InvalidPassphraseException".to_string()];
        assert_eq!(friendly(&l), t!("Mot de passe incorrect."));
        let l = vec!["a".into(), "".into(), "b".into()];
        assert_eq!(friendly(&l), "a\nb");
    }

    #[test]
    fn choix_du_montage() {
        let text = "Available mounters:\n* org.cryptomator.frontend.fuse.mount.LinuxFuseMountProvider\n\
                    * org.cryptomator.frontend.webdav.mount.FallbackMounter.\n\
                    org.cryptomator.frontend.fuse.mount.WinFspNetworkMountProvider, org.cryptomator.frontend.fuse.mount.WinFspMountProvider";
        let names = mounter_names(text);
        assert_eq!(names.len(), 4);
        assert!(names.contains(&"org.cryptomator.frontend.webdav.mount.FallbackMounter".to_string()));
        let picked = pick_mounter(&names).unwrap();
        if cfg!(windows) {
            assert!(picked.ends_with(".WinFspMountProvider"));
        } else {
            assert!(picked.ends_with(".LinuxFuseMountProvider"));
        }
        // WebDAV seul : rien de bon à prendre
        assert_eq!(pick_mounter(&["org.cryptomator.frontend.webdav.mount.FallbackMounter".to_string()]), None);
    }

    #[test]
    fn derniere_version() {
        let json = r#"{"tag_name":"0.6.2","assets":[
            {"name":"cryptomator-cli-0.6.2-linux-x64.zip","size":45907948,
             "browser_download_url":"https://github.com/cryptomator/cli/releases/download/0.6.2/cryptomator-cli-0.6.2-linux-x64.zip"},
            {"name":"cryptomator-cli-0.6.2-win-x64.zip","size":40894036,
             "browser_download_url":"https://github.com/cryptomator/cli/releases/download/0.6.2/cryptomator-cli-0.6.2-win-x64.zip"},
            {"name":"cryptomator-cli-0.6.2-linux-aarch64.zip","size":45689886,
             "browser_download_url":"https://github.com/cryptomator/cli/releases/download/0.6.2/cryptomator-cli-0.6.2-linux-aarch64.zip"}]}"#;
        if let Some(suffix) = asset_suffix() {
            let (tag, url, size) = latest_asset(json).unwrap();
            assert_eq!(tag, "0.6.2");
            assert!(url.ends_with(suffix));
            assert!(size > 40_000_000);
        }
        // Adresse hors du dépôt officiel : refusée
        let bad = json.replace("https://github.com/cryptomator/cli/", "https://exemple.org/");
        assert!(latest_asset(&bad).is_err() || asset_suffix().is_none());
    }

    #[test]
    fn effacement() {
        wipe("secret".to_string());
    }
}
