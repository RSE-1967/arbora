//! Disques SharePoint (Microsoft 365), montés comme des dossiers avec rclone.
//!
//! Repris de l'application « Disques SharePoint » (sharepoint-mount) et intégré à
//! Arbora : la vue Réseau et la barre latérale montrent les disques, la fenêtre
//! d'ajout est dans `app/sharepoint_ui.rs`. rclone fait le vrai travail : connexion
//! Microsoft (OAuth dans le navigateur), choix de la bibliothèque de documents,
//! montage FUSE avec cache local.
//!
//! Linux seulement pour l'instant (FUSE). Réglages : ~/.config/arbora/sharepoint ;
//! les disques de l'ancienne application (~/.config/sharepoint-mount/config.toml)
//! sont repris au premier lancement. Les connexions elles-mêmes restent dans
//! ~/.config/rclone/rclone.conf.
//!
//! Arbora — créé par Roberto Segalla (RSE).

use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

/// Un disque SharePoint configuré
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    /// Nom affiché (unique)
    pub name: String,
    /// Connexion rclone (sans le « : »)
    pub remote: String,
    /// Adresse du site SharePoint
    pub site_url: String,
    /// Sous-dossier facultatif dans la bibliothèque
    pub subpath: String,
    /// Dossier local où le disque apparaît
    pub mount_point: PathBuf,
    pub read_only: bool,
    /// Monté à l'ouverture de session
    pub auto_mount: bool,
}

impl Drive {
    /// Adresse de l'élément « non monté » dans la vue Réseau
    pub fn uri(&self) -> PathBuf {
        PathBuf::from(format!("{SCHEME}{}", self.name))
    }
}

/// Préfixe des éléments « disque non monté » de la vue Réseau
pub const SCHEME: &str = "sharepoint://";

/// Montage FUSE : Linux seulement
pub fn supported() -> bool {
    cfg!(target_os = "linux")
}

// ---------------------------------------------------------------- réglages

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn config_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| home().join(".config")).join(crate::desktop::APP_DIR).join("sharepoint")
}

/// Disques configurés. Au premier lancement, ceux de l'ancienne application
/// « Disques SharePoint » sont repris (et enregistrés dans le format d'Arbora).
pub fn load() -> Vec<Drive> {
    if !supported() {
        return Vec::new();
    }
    if let Ok(text) = std::fs::read_to_string(config_path()) {
        return parse(&text);
    }
    let old = dirs::config_dir().unwrap_or_else(|| home().join(".config")).join("sharepoint-mount").join("config.toml");
    let list = std::fs::read_to_string(old).map(|t| parse_old_toml(&t)).unwrap_or_default();
    if !list.is_empty() {
        let _ = save(&list);
    }
    list
}

/// Enregistre les disques, et le montage à l'ouverture de session s'il en faut un
pub fn save(list: &[Drive]) -> Result<(), String> {
    let path = config_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, to_text(list)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    set_autostart(list.iter().any(|d| d.auto_mount))
}

fn yes(v: &str) -> bool {
    matches!(v.trim(), "oui" | "true" | "1")
}

fn yes_no(b: bool) -> &'static str {
    if b {
        "oui"
    } else {
        "non"
    }
}

/// Format : un bloc « [Nom] » par disque, puis des lignes « clé = valeur »
pub fn parse(text: &str) -> Vec<Drive> {
    let mut list: Vec<Drive> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            list.push(Drive {
                name: name.trim().to_string(),
                remote: String::new(),
                site_url: String::new(),
                subpath: String::new(),
                mount_point: PathBuf::new(),
                read_only: false,
                auto_mount: false,
            });
            continue;
        }
        let (Some(d), Some((k, v))) = (list.last_mut(), line.split_once('=')) else { continue };
        let v = v.trim();
        match k.trim() {
            "connexion" => d.remote = v.to_string(),
            "site" => d.site_url = v.to_string(),
            "sous_dossier" => d.subpath = v.to_string(),
            "dossier" => d.mount_point = PathBuf::from(v),
            "lecture_seule" => d.read_only = yes(v),
            "automatique" => d.auto_mount = yes(v),
            _ => {}
        }
    }
    list.retain(|d| !d.name.is_empty() && !d.remote.is_empty() && !d.mount_point.as_os_str().is_empty());
    list
}

pub fn to_text(list: &[Drive]) -> String {
    let mut s = String::from("# Disques SharePoint d'Arbora (connexions rclone)\n");
    for d in list {
        s.push_str(&format!(
            "\n[{}]\nconnexion = {}\nsite = {}\nsous_dossier = {}\ndossier = {}\nlecture_seule = {}\nautomatique = {}\n",
            d.name,
            d.remote,
            d.site_url,
            d.subpath,
            d.mount_point.display(),
            yes_no(d.read_only),
            yes_no(d.auto_mount)
        ));
    }
    s
}

/// Fichier config.toml de l'ancienne application : des blocs « [[mounts]] » et
/// des lignes « clé = "texte" » ou « clé = true »
pub fn parse_old_toml(text: &str) -> Vec<Drive> {
    let mut list: Vec<Drive> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line == "[[mounts]]" {
            list.push(Drive {
                name: String::new(),
                remote: String::new(),
                site_url: String::new(),
                subpath: String::new(),
                mount_point: PathBuf::new(),
                read_only: false,
                auto_mount: false,
            });
            continue;
        }
        let (Some(d), Some((k, v))) = (list.last_mut(), line.split_once('=')) else { continue };
        let v = v.trim();
        let text = v
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .map(|s| s.replace("\\\"", "\"").replace("\\\\", "\\"))
            .unwrap_or_else(|| v.to_string());
        match k.trim() {
            "name" => d.name = clean_name(&text),
            "remote" => d.remote = text,
            "site_url" => d.site_url = text,
            "subpath" => d.subpath = text,
            "mount_point" => d.mount_point = PathBuf::from(text),
            "read_only" => d.read_only = v == "true",
            "auto_mount" => d.auto_mount = v == "true",
            _ => {}
        }
    }
    list.retain(|d| !d.name.is_empty() && !d.remote.is_empty() && !d.mount_point.as_os_str().is_empty());
    list
}

/// Nom de disque utilisable : sans crochets (format du fichier) ni « / »
pub fn clean_name(s: &str) -> String {
    s.trim().replace('[', "(").replace(']', ")").replace('/', "-")
}

/// Dossier proposé par défaut : ~/SharePoint/<nom>
pub fn default_mount_point(name: &str) -> PathBuf {
    let n = clean_name(name);
    home().join("SharePoint").join(if n.is_empty() { "SharePoint".to_string() } else { n })
}

/// « ~/SharePoint/Cours » -> chemin complet
pub fn expand_home(s: &str) -> PathBuf {
    let s = s.trim();
    if s == "~" {
        home()
    } else if let Some(rest) = s.strip_prefix("~/") {
        home().join(rest)
    } else {
        PathBuf::from(s)
    }
}

/// Garde seulement le site dans une adresse copiée depuis le navigateur, sous-sites
/// compris :
/// https://ecole.sharepoint.com/sites/Equipe/Sous/Documents%20partages/Forms/AllItems.aspx
///   -> https://ecole.sharepoint.com/sites/Equipe/Sous
pub fn clean_site_url(url: &str) -> Option<String> {
    let url = url.trim().split(['?', '#']).next().unwrap_or("");
    let rest = url.strip_prefix("https://")?;
    let host = rest.split('/').next()?;
    if !host.ends_with(".sharepoint.com") {
        return None;
    }
    let segments: Vec<&str> = rest[host.len()..].split('/').filter(|s| !s.is_empty()).collect();
    if !matches!(segments.first(), Some(&"sites") | Some(&"teams")) || segments.len() < 2 {
        return Some(format!("https://{host}"));
    }
    // On coupe dès qu'on arrive dans une bibliothèque, une liste ou une page
    let mut keep: Vec<&str> = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        let low = seg.to_lowercase();
        let is_page = low.ends_with(".aspx");
        let is_system = matches!(low.as_str(), "_layouts" | "sitepages" | "pages" | "lists" | "siteassets" | "forms" | "_api");
        // « …/NomBibliotheque/Forms/AllItems.aspx » : le segment avant Forms est une bibliothèque
        let next_is_forms = segments.get(i + 1).is_some_and(|s| s.eq_ignore_ascii_case("forms"));
        if i >= 2 && (is_page || is_system || is_known_library(&low) || next_is_forms) {
            break;
        }
        keep.push(seg);
    }
    Some(format!("https://{host}/{}", keep.join("/")))
}

/// Noms par défaut de la bibliothèque « Documents » selon la langue du site
fn is_known_library(low: &str) -> bool {
    let decoded = low.replace("%20", " ");
    matches!(
        decoded.as_str(),
        "shared documents"
            | "documents partages"
            | "documents partagés"
            | "documents partag%c3%a9s"
            | "freigegebene dokumente"
            | "documenti condivisi"
            | "documents"
            | "dokumente"
            | "documenti"
    )
}

// ---------------------------------------------------------------- rclone

/// Chemin de rclone : celui livré avec l'ancienne application, puis le PATH,
/// puis Homebrew (les applications lancées depuis le menu n'ont pas toujours
/// Homebrew dans leur PATH)
pub fn bin() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let mut c: Vec<PathBuf> = Vec::new();
        c.push(home().join(".local/lib/arbora/rclone"));
        c.push(home().join(".local/lib/sharepoint-mount/rclone"));
        if let Some(path) = std::env::var_os("PATH") {
            c.extend(std::env::split_paths(&path).map(|d| d.join("rclone")));
        }
        c.push(home().join(".local/bin/rclone"));
        c.push(PathBuf::from("/home/linuxbrew/.linuxbrew/bin/rclone"));
        c.push(PathBuf::from("/usr/bin/rclone"));
        c.into_iter().find(|p| p.is_file()).unwrap_or_else(|| PathBuf::from("rclone"))
    })
}

/// rclone est-il installé ?
pub fn available() -> bool {
    bin().is_absolute()
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let prog = cmd.get_program().to_string_lossy().to_string();
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| tf!("Impossible de lancer {} : {}", prog, e))?;
    if out.status.success() {
        return Ok(());
    }
    let err = last_lines(&String::from_utf8_lossy(&out.stderr), 4);
    Err(if err.is_empty() { tf!("{} a échoué (code {})", prog, out.status.code().unwrap_or(-1)) } else { err })
}

/// Messages de rclone et de FUSE traduits en conseils
fn friendly(err: String) -> String {
    let low = err.to_lowercase();
    if low.contains("resource busy") {
        t!("Des fichiers de ce disque sont encore ouverts (document, terminal). Fermez-les, puis réessayez, ou forcez le démontage.").to_string()
    } else if low.contains("didn't find section in config file") {
        t!("La connexion de ce disque n'existe plus. Supprimez le disque et ajoutez-le à nouveau.").to_string()
    } else if low.contains("invalid_grant") || (low.contains("token") && low.contains("expired")) {
        t!("La connexion Microsoft a expiré. Supprimez le disque et ajoutez-le à nouveau.").to_string()
    } else {
        err
    }
}

pub fn list_remotes() -> Vec<String> {
    Command::new(bin())
        .arg("listremotes")
        .stdin(Stdio::null())
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().trim_end_matches(':').to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

pub fn delete_remote(name: &str) -> Result<(), String> {
    run(Command::new(bin()).args(["config", "delete", name]))
}

/// « Cours élec » -> « sp-cours-elec »
pub fn remote_slug(display: &str) -> String {
    let mut slug = String::new();
    for c in display.to_lowercase().chars() {
        let c = match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c if c.is_ascii_alphanumeric() => c,
            _ => '-',
        };
        if !(c == '-' && slug.ends_with('-')) {
            slug.push(c);
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "sp".to_string()
    } else {
        format!("sp-{slug}")
    }
}

/// Nom de connexion rclone libre pour ce disque
pub fn unique_remote_name(display: &str) -> String {
    let base = remote_slug(display);
    let existing = list_remotes();
    let mut name = base.clone();
    let mut i = 2;
    while existing.contains(&name) {
        name = format!("{base}-{i}");
        i += 1;
    }
    name
}

// ---------------------------------------------------------------- montages

/// /proc/mounts écrit les espaces et les barres obliques inverses en octal (\040)
pub fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 4 <= b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 4], 8) {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Points de montage FUSE actifs
pub fn mounted_paths() -> Vec<PathBuf> {
    let text = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let mut it = line.split_whitespace();
            let _src = it.next()?;
            let mp = it.next()?;
            let fstype = it.next()?;
            fstype.starts_with("fuse").then(|| PathBuf::from(unescape_mount(mp)))
        })
        .collect()
}

/// Chemin réel (sur Bluefin, /home est un lien vers /var/home)
fn normalize(p: &Path) -> PathBuf {
    match (p.parent(), p.file_name()) {
        (Some(parent), Some(name)) => parent.canonicalize().map(|c| c.join(name)).unwrap_or_else(|_| p.to_path_buf()),
        _ => p.to_path_buf(),
    }
}

pub fn is_mounted_in(list: &[PathBuf], p: &Path) -> bool {
    let n = normalize(p);
    list.iter().any(|m| *m == n || m == p)
}

pub fn is_mounted(p: &Path) -> bool {
    is_mounted_in(&mounted_paths(), p)
}

fn log_path(remote: &str) -> PathBuf {
    let dir = dirs::cache_dir().unwrap_or_else(|| PathBuf::from("/tmp")).join(crate::desktop::APP_DIR);
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("sharepoint-{remote}.log"))
}

/// Monte le disque (rclone en arrière-plan) et attend qu'il soit prêt
pub fn mount(d: &Drive) -> Result<(), String> {
    let mp = &d.mount_point;
    if is_mounted(mp) {
        return Ok(());
    }
    std::fs::create_dir_all(mp).map_err(|e| tf!("Impossible de créer le dossier {} : {}", mp.display(), e))?;
    if std::fs::read_dir(mp).map(|mut r| r.next().is_some()).unwrap_or(false) {
        return Err(tf!("Le dossier {} n'est pas vide : choisissez un dossier vide dans « Modifier ».", mp.display()));
    }
    let mut source = format!("{}:", d.remote);
    let sub = d.subpath.trim().trim_matches('/');
    if !sub.is_empty() {
        source.push_str(sub);
    }
    let log = log_path(&d.remote);
    let before = std::fs::metadata(&log).map(|m| m.len()).unwrap_or(0);

    let mut cmd = Command::new(bin());
    cmd.arg("mount")
        .arg(&source)
        .arg(mp)
        .args([
            "--daemon",
            // Cache local : Word, Excel et LibreOffice ouvrent et enregistrent normalement
            "--vfs-cache-mode",
            "full",
            "--vfs-cache-max-age",
            "24h",
            "--vfs-cache-max-size",
            "5G",
            // Les changements des collègues apparaissent en une minute environ
            "--dir-cache-time",
            "1m",
            "--poll-interval",
            "1m",
            // SharePoint modifie les fichiers Office à l'envoi : sans ces options,
            // rclone croit à une erreur et renvoie le fichier en boucle
            "--ignore-checksum",
            "--ignore-size",
            "--log-level",
            "NOTICE",
        ])
        .arg("--volname")
        .arg(&d.name)
        .arg("--log-file")
        .arg(&log);
    if d.read_only {
        cmd.arg("--read-only");
    }
    // Sorties vers /dev/null : le processus détaché les garderait ouvertes
    let status = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| tf!("Impossible de lancer rclone : {}", e))?;
    if status.success() && is_mounted(mp) {
        return Ok(());
    }
    let mut text = String::new();
    if let Ok(mut f) = std::fs::File::open(&log) {
        let _ = f.read_to_string(&mut text);
    }
    let msg = last_lines(text.get(before as usize..).unwrap_or(&text), 4);
    Err(friendly(if msg.is_empty() {
        tf!("Le montage a échoué. Journal : {}", log.display())
    } else {
        format!("{msg}\n({})", log.display())
    }))
}

pub fn unmount(mp: &Path, force: bool) -> Result<(), String> {
    let flag = if force { "-uz" } else { "-u" };
    // fusermount3 (FUSE 3, Fedora et Bluefin), sinon l'ancien fusermount
    let in_path = |prog: &str| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()));
    let prog = if in_path("fusermount3") || !in_path("fusermount") { "fusermount3" } else { "fusermount" };
    run(Command::new(prog).arg(flag).arg(mp)).map_err(friendly)
}

/// `arbora --mount-sharepoint` (ouverture de session) : monte les disques
/// « automatiques », en réessayant tant que le réseau n'est pas prêt
pub fn mount_auto() -> i32 {
    let mut code = 0;
    for d in load().iter().filter(|d| d.auto_mount) {
        let mut result = Err(String::new());
        for attempt in 0..6 {
            result = mount(d);
            if result.is_ok() {
                break;
            }
            if attempt < 5 {
                thread::sleep(Duration::from_secs(10));
            }
        }
        if let Err(e) = result {
            eprintln!("{} : {e}", d.name);
            code = 1;
        }
    }
    code
}

/// `arbora --unmount-sharepoint` : démonte tous les disques
pub fn unmount_all() -> i32 {
    let mounted = mounted_paths();
    let mut code = 0;
    for d in load() {
        if is_mounted_in(&mounted, &d.mount_point) {
            if let Err(e) = unmount(&d.mount_point, false) {
                eprintln!("{} : {e}", d.name);
                code = 1;
            }
        }
    }
    code
}

/// Ancien nom (RSE-FS) du raccourci de montage à l'ouverture de session : remplacé
/// par celui d'Arbora, qui lance le nouveau programme
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn migrate_autostart() {
    let dir = dirs::config_dir().unwrap_or_else(|| home().join(".config")).join("autostart");
    let old = dir.join("rse-fs-sharepoint.desktop");
    if old.exists() {
        let _ = std::fs::remove_file(&old);
        let _ = set_autostart(load().iter().any(|d| d.auto_mount));
    }
}

/// Montage à l'ouverture de session : un raccourci dans ~/.config/autostart
fn set_autostart(on: bool) -> Result<(), String> {
    let file = dirs::config_dir().unwrap_or_else(|| home().join(".config")).join("autostart").join("arbora-sharepoint.desktop");
    if !on {
        if file.exists() {
            std::fs::remove_file(&file).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    let content = format!(
        "[Desktop Entry]\nType=Application\nName=Arbora SharePoint\nExec=\"{}\" --mount-sharepoint\n\
         Icon={}\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\nX-GNOME-Autostart-Delay=10\n",
        crate::desktop::launch_path().display(),
        crate::desktop::APP_ID
    );
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, content).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- connexion

/// Messages envoyés à la fenêtre pendant la connexion à Microsoft 365
pub enum SetupEvent {
    Log(String),
    /// Lien de connexion, si le navigateur ne s'ouvre pas tout seul
    Link(String),
    /// rclone demande un choix (quelle bibliothèque de documents)
    Ask { title: String, options: Vec<(String, String)>, reply: Sender<Option<String>> },
    Done(Result<(), String>),
}

#[derive(Clone)]
pub struct SetupParams {
    pub remote: String,
    pub site_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub tenant: String,
}

/// Processus rclone en cours, pour l'arrêter si on annule
pub type ChildPid = Arc<Mutex<Option<u32>>>;

pub fn kill(pid: &ChildPid) {
    if let Some(p) = *pid.lock().unwrap_or_else(|e| e.into_inner()) {
        let _ = Command::new("kill").arg(p.to_string()).status();
    }
}

/// Crée la connexion rclone « onedrive » vers une bibliothèque SharePoint, en
/// répondant une à une aux questions de rclone (mode non interactif). En cas
/// d'échec, la connexion à moitié créée est retirée.
pub fn run_setup(p: SetupParams, tx: Sender<SetupEvent>, pid: ChildPid) {
    let r = setup_inner(&p, &tx, &pid);
    if r.is_err() {
        let _ = delete_remote(&p.remote);
    }
    let _ = tx.send(SetupEvent::Done(r));
}

fn setup_inner(p: &SetupParams, tx: &Sender<SetupEvent>, pid: &ChildPid) -> Result<(), String> {
    let mut args: Vec<String> = vec!["config".into(), "create".into(), p.remote.clone(), "onedrive".into()];
    for (k, v) in [("client_id", &p.client_id), ("client_secret", &p.client_secret), ("tenant", &p.tenant)] {
        if !v.trim().is_empty() {
            args.push(format!("{k}={}", v.trim()));
        }
    }
    args.push("--non-interactive".into());
    let _ = tx.send(SetupEvent::Log(t!("Démarrage de la connexion…").to_string()));
    let mut resp = run_json(&args, tx, pid)?;
    let mut last_question = String::new();
    for _ in 0..30 {
        let state = resp["State"].as_str().unwrap_or("").to_string();
        let error = resp["Error"].as_str().unwrap_or("").to_string();
        if state.is_empty() {
            return if error.is_empty() { Ok(()) } else { Err(error) };
        }
        let opt = &resp["Option"];
        let qname = opt["Name"].as_str().unwrap_or("").to_string();
        if !error.is_empty() {
            if qname == last_question {
                return Err(format!("rclone : {error}"));
            }
            let _ = tx.send(SetupEvent::Log(format!("rclone : {error}")));
        }
        let answer = answer_for(&qname, opt, p, tx)?;
        last_question = qname;
        let cont: Vec<String> = vec![
            "config".into(),
            "update".into(),
            p.remote.clone(),
            "--continue".into(),
            "--state".into(),
            state,
            "--result".into(),
            answer,
            "--non-interactive".into(),
        ];
        resp = run_json(&cont, tx, pid)?;
    }
    Err(t!("La connexion s'est interrompue (trop d'étapes).").to_string())
}

fn value_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn answer_for(name: &str, opt: &Value, p: &SetupParams, tx: &Sender<SetupEvent>) -> Result<String, String> {
    let examples: Vec<(String, String)> = opt["Examples"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|e| {
                    let v = value_str(&e["Value"]);
                    let h = e["Help"].as_str().unwrap_or("").trim().to_string();
                    let h = if h.is_empty() { v.clone() } else { h };
                    (v, h)
                })
                .collect()
        })
        .unwrap_or_default();
    let log = |s: String| {
        let _ = tx.send(SetupEvent::Log(s));
    };
    let answer = match name {
        "config_is_local" => {
            log(t!("Ouverture du navigateur pour la connexion Microsoft…").to_string());
            "true".to_string()
        }
        "config_type" => "url".to_string(),
        "config_site_url" => {
            log(t!("Connexion réussie. Recherche du site SharePoint…").to_string());
            p.site_url.clone()
        }
        "config_drive_ok" => "true".to_string(),
        "config_driveid" if examples.len() == 1 => {
            log(tf!("Bibliothèque trouvée : {}", examples[0].1));
            examples[0].0.clone()
        }
        _ if examples.len() > 1 => {
            let title = if name == "config_driveid" {
                t!("Ce site contient plusieurs bibliothèques. Laquelle voulez-vous monter ?").to_string()
            } else {
                opt["Help"].as_str().unwrap_or(name).lines().next().unwrap_or(name).to_string()
            };
            let (rtx, rrx) = mpsc::channel();
            tx.send(SetupEvent::Ask { title, options: examples, reply: rtx }).map_err(|_| t!("Annulé.").to_string())?;
            rrx.recv().ok().flatten().ok_or_else(|| t!("Annulé.").to_string())?
        }
        _ => value_str(&opt["Default"]),
    };
    Ok(answer)
}

fn run_json(args: &[String], tx: &Sender<SetupEvent>, pid: &ChildPid) -> Result<Value, String> {
    let mut child = Command::new(bin())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| tf!("Impossible de lancer rclone : {}", e))?;
    *pid.lock().unwrap_or_else(|e| e.into_inner()) = Some(child.id());

    // Le lien de connexion local (http://127.0.0.1:53682/…) arrive sur stderr
    let stderr = child.stderr.take();
    let tx2 = tx.clone();
    let err_thread = thread::spawn(move || {
        let mut all = String::new();
        if let Some(stderr) = stderr {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(pos) = line.find("http://127.0.0.1") {
                    let url = line[pos..].split_whitespace().next().unwrap_or("").to_string();
                    let _ = tx2.send(SetupEvent::Link(url));
                }
                all.push_str(&line);
                all.push('\n');
            }
        }
        all
    });
    let mut out = String::new();
    if let Some(mut so) = child.stdout.take() {
        let _ = so.read_to_string(&mut out);
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    *pid.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let err = err_thread.join().unwrap_or_default();

    let parsed = out
        .find('{')
        .and_then(|i| serde_json::Deserializer::from_str(&out[i..]).into_iter::<Value>().next().and_then(|r| r.ok()));
    match parsed {
        Some(v) => Ok(v),
        None if status.success() => Err(t!("Réponse inattendue de rclone.").to_string()),
        None => {
            let msg = last_lines(&err, 5);
            Err(if msg.is_empty() { t!("rclone s'est arrêté.").to_string() } else { msg })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresses() {
        let c = |u: &str| clean_site_url(u);
        assert_eq!(
            c("https://ecole.sharepoint.com/sites/enseignants/Classe-A/Documents%20partages/Forms/AllItems.aspx").as_deref(),
            Some("https://ecole.sharepoint.com/sites/enseignants/Classe-A")
        );
        assert_eq!(c("https://ecole.sharepoint.com/sites/Equipe/Shared%20Documents/Forms/AllItems.aspx?x=1").as_deref(), Some("https://ecole.sharepoint.com/sites/Equipe"));
        assert_eq!(c("https://ecole.sharepoint.com/sites/Equipe/Cours/Forms/AllItems.aspx").as_deref(), Some("https://ecole.sharepoint.com/sites/Equipe"));
        assert_eq!(c("https://ecole.sharepoint.com/teams/Prof/").as_deref(), Some("https://ecole.sharepoint.com/teams/Prof"));
        assert_eq!(c("https://ecole.sharepoint.com/").as_deref(), Some("https://ecole.sharepoint.com"));
        assert_eq!(c("https://google.com/sites/x"), None);
    }

    #[test]
    fn fichier_aller_retour() {
        let d = Drive {
            name: "Cours élec".into(),
            remote: "sp-cours-elec".into(),
            site_url: "https://ecole.sharepoint.com/sites/Elec".into(),
            subpath: "2026".into(),
            mount_point: PathBuf::from("/home/prof/SharePoint/Cours élec"),
            read_only: true,
            auto_mount: true,
        };
        assert_eq!(parse(&to_text(&[d.clone()])), vec![d]);
    }

    #[test]
    fn reprise_ancienne_application() {
        let t = "[[mounts]]\nname = \"Cours\"\nremote = \"sp-cours\"\nsite_url = \"https://e.sharepoint.com/sites/C\"\nsubpath = \"\"\nmount_point = \"/home/prof/SharePoint/Cours\"\nread_only = false\nauto_mount = true\n\n[[mounts]]\nname = \"Vide\"\n";
        let l = parse_old_toml(t);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].remote, "sp-cours");
        assert!(l[0].auto_mount && !l[0].read_only);
    }

    #[test]
    fn noms() {
        assert_eq!(remote_slug("Cours élec"), "sp-cours-elec");
        assert_eq!(remote_slug("  "), "sp");
        assert_eq!(unescape_mount("/home/a/Cours\\040elec"), "/home/a/Cours elec");
        assert_eq!(clean_name("A [b]/c"), "A (b)-c");
    }
}
