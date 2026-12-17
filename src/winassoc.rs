//! « Ouvrir avec » sous Windows.
//!
//! Depuis Windows 10, un programme ne peut plus changer lui-même l'application par
//! défaut du système (le choix est protégé par une empreinte que seul l'Explorateur
//! sait calculer). Arbora garde donc ses propres associations, extension par
//! extension, dans `%APPDATA%\arbora\associations` :
//!
//! ```text
//! .pdf = Adobe Acrobat | "C:\Program Files\Adobe\Acrobat DC\Acrobat\Acrobat.exe" "%1"
//! .txt = Notepad++ | "C:\Program Files\Notepad++\notepad++.exe" "%1"
//! ```
//!
//! Un double-clic dans Arbora utilise cette application ; l'Explorateur garde la sienne.
//! La liste des applications proposées est lue dans le registre (`reg query`), aux
//! mêmes endroits que la boîte « Ouvrir avec » de Windows.
//!
//! L'analyse des textes (fichier d'associations, sortie de `reg`, lignes de commande)
//! est indépendante du système et testée sous Linux.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Application Windows : nom affiché et ligne de commande du registre (avec %1)
#[derive(Clone, Debug, PartialEq)]
pub struct WinApp {
    pub name: String,
    pub command: String,
}

// ---------------------------------------------------------------------------
// Associations enregistrées
// ---------------------------------------------------------------------------

fn assoc_path() -> PathBuf {
    crate::app::settings_path().with_file_name("associations")
}

/// Extension en minuscules avec son point (« .pdf »), vide s'il n'y en a pas
pub fn ext_of(path: &Path) -> String {
    path.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default()
}

pub fn parse(text: &str) -> HashMap<String, WinApp> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((ext, rest)) = line.split_once('=') else { continue };
        let Some((name, command)) = rest.split_once('|') else { continue };
        let (ext, name, command) = (ext.trim().to_lowercase(), name.trim(), command.trim());
        if ext.starts_with('.') && !name.is_empty() && !command.is_empty() {
            m.insert(ext, WinApp { name: name.to_string(), command: command.to_string() });
        }
    }
    m
}

pub fn to_text(m: &HashMap<String, WinApp>) -> String {
    let mut keys: Vec<&String> = m.keys().collect();
    keys.sort();
    let mut s = String::from("# Associations d'Arbora : extension = nom | commande\n");
    for k in keys {
        let a = &m[k];
        // Le nom ne doit contenir ni « | » ni retour à la ligne
        let name = a.name.replace(['|', '\n', '\r'], " ");
        s.push_str(&format!("{} = {} | {}\n", k, name.trim(), a.command.replace(['\n', '\r'], " ")));
    }
    s
}

pub fn load() -> HashMap<String, WinApp> {
    std::fs::read_to_string(assoc_path()).map(|t| parse(&t)).unwrap_or_default()
}

/// Application choisie dans Arbora pour ce fichier
pub fn get(path: &Path) -> Option<WinApp> {
    let ext = ext_of(path);
    if ext.is_empty() {
        return None;
    }
    load().remove(&ext)
}

/// Enregistre (Some) ou retire (None) l'association d'une extension
pub fn set(ext: &str, app: Option<&WinApp>) -> std::io::Result<()> {
    let mut m = load();
    match app {
        Some(a) => {
            m.insert(ext.to_lowercase(), a.clone());
        }
        None => {
            m.remove(&ext.to_lowercase());
        }
    }
    let p = assoc_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(p, to_text(&m))
}

// ---------------------------------------------------------------------------
// Lignes de commande
// ---------------------------------------------------------------------------

/// Remplace %VAR% par la variable d'environnement (laissée telle quelle si absente)
pub fn expand_env(s: &str, get: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 && after[..j].chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '(' || c == ')') && !after[..j].chars().all(|c| c.is_ascii_digit()) => {
                let name = &after[..j];
                match get(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Sépare le programme du reste : « "C:\a b\x.exe" "%1" » → (C:\a b\x.exe, "%1")
pub fn split_command(cmd: &str) -> (String, String) {
    let cmd = cmd.trim();
    if let Some(rest) = cmd.strip_prefix('"') {
        if let Some(end) = rest.find('"') {
            return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
        }
        return (rest.to_string(), String::new());
    }
    // Sans guillemets : le chemin peut contenir des espaces, on coupe après « .exe »
    let low = cmd.to_lowercase();
    if let Some(i) = low.find(".exe") {
        let end = i + 4;
        if end == cmd.len() || cmd[end..].starts_with(' ') {
            return (cmd[..end].to_string(), cmd[end..].trim().to_string());
        }
    }
    match cmd.split_once(' ') {
        Some((a, b)) => (a.to_string(), b.trim().to_string()),
        None => (cmd.to_string(), String::new()),
    }
}

/// Arguments pour un fichier : %1 et %L reçoivent le chemin, %* et %2… disparaissent.
/// Sans %1 dans la commande, le chemin est ajouté à la fin.
pub fn build_args(template: &str, file: &str) -> String {
    let quoted = format!("\"{}\"", file);
    let mut s = template.to_string();
    let mut used = false;
    for tok in ["%1", "%L", "%l"] {
        let q = format!("\"{}\"", tok);
        if s.contains(&q) {
            s = s.replace(&q, &quoted);
            used = true;
        }
        if s.contains(tok) {
            s = s.replace(tok, &quoted);
            used = true;
        }
    }
    s = s.replace("\"%*\"", "").replace("%*", "");
    for n in 2..=9 {
        s = s.replace(&format!("\"%{}\"", n), "").replace(&format!("%{}", n), "");
    }
    let s = s.trim().to_string();
    if used {
        s
    } else if s.is_empty() {
        quoted
    } else {
        format!("{} {}", s, quoted)
    }
}

/// Nom lisible d'une application d'après son programme
pub fn app_name(exe: &str, args: &str) -> String {
    // Découpage à la main : sous Linux (tests), Path ne connaît pas « \\ »
    let stem = |p: &str| {
        let file = p.trim().trim_matches('"').rsplit(['\\', '/']).next().unwrap_or("").to_string();
        match file.rfind('.') {
            Some(i) if i > 0 => file[..i].to_string(),
            _ => file,
        }
    };
    let mut s = stem(exe);
    // rundll32 « x.dll, Point » : c'est la DLL qui compte (Visionneuse de photos)
    if s.eq_ignore_ascii_case("rundll32") {
        if let Some(dll) = args.split(',').next() {
            s = stem(dll.trim());
        }
    }
    let known = match s.to_lowercase().as_str() {
        "winword" => Some("Microsoft Word"),
        "excel" => Some("Microsoft Excel"),
        "powerpnt" => Some("Microsoft PowerPoint"),
        "outlook" => Some("Microsoft Outlook"),
        "onenote" => Some("Microsoft OneNote"),
        "msaccess" => Some("Microsoft Access"),
        "mspub" => Some("Microsoft Publisher"),
        "visio" => Some("Microsoft Visio"),
        "msedge" => Some("Microsoft Edge"),
        "soffice" | "swriter" | "scalc" | "simpress" => Some("LibreOffice"),
        "notepad" => Some(t!("Bloc-notes")),
        "notepad++" => Some("Notepad++"),
        "wordpad" => Some("WordPad"),
        "mspaint" => Some("Paint"),
        "acrobat" => Some("Adobe Acrobat"),
        "acrord32" => Some("Adobe Acrobat Reader"),
        "photoshop" => Some("Adobe Photoshop"),
        "illustrator" => Some("Adobe Illustrator"),
        "chrome" => Some("Google Chrome"),
        "firefox" => Some("Firefox"),
        "vlc" => Some("VLC"),
        "code" => Some("Visual Studio Code"),
        "gimp-2.10" | "gimp" => Some("GIMP"),
        "inkscape" => Some("Inkscape"),
        "sumatrapdf" => Some("SumatraPDF"),
        "7zfm" => Some("7-Zip"),
        "photoviewer" => Some(t!("Visionneuse de photos Windows")),
        "wmplayer" => Some("Windows Media Player"),
        _ => None,
    };
    if let Some(k) = known {
        return k.to_string();
    }
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => s,
    }
}

// ---------------------------------------------------------------------------
// Registre
// ---------------------------------------------------------------------------

/// Valeurs d'une sortie de `reg query` : (nom, données). Le nom de la valeur par
/// défaut est traduit par Windows (« (Default) », « (Standard) »…) : on le rend vide.
pub fn parse_reg_values(out: &str) -> Vec<(String, String)> {
    let mut v = Vec::new();
    for line in out.lines() {
        if !line.starts_with(' ') {
            continue;
        }
        let Some(i) = line.find("    REG_") else { continue };
        let name = line[..i].trim();
        let rest = &line[i + 4..];
        let data = rest.split_once("    ").map(|(_, d)| d.trim()).unwrap_or("");
        let name = if name.starts_with('(') && name.ends_with(')') { "" } else { name };
        v.push((name.to_string(), data.to_string()));
    }
    v
}

/// Sous-clés listées par `reg query` (dernier élément du chemin)
pub fn parse_reg_subkeys(out: &str, parent: &str) -> Vec<String> {
    let parent = parent.trim_end_matches('\\').to_lowercase();
    out.lines()
        .map(str::trim)
        .filter(|l| l.to_lowercase().starts_with(&format!("{}\\", parent)))
        .filter_map(|l| l.rsplit('\\').next().map(str::to_string))
        .collect()
}

/// Sortie de `reg query … /s` : chaque clé avec ses valeurs
pub fn parse_reg_tree(out: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut v: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for line in out.lines() {
        if line.starts_with("HKEY_") {
            v.push((line.trim().to_string(), Vec::new()));
        } else if let Some((_, vals)) = v.last_mut() {
            vals.extend(parse_reg_values(line));
        }
    }
    v
}

/// Commandes de toutes les applications connues du registre : celles déclarées pour
/// « Ouvrir avec » (HKCR\Applications) et celles du menu Démarrer (App Paths)
pub fn all_commands(applications: &str, app_paths: &[&str]) -> Vec<String> {
    let mut cmds = Vec::new();
    for (key, vals) in parse_reg_tree(applications) {
        if key.to_lowercase().ends_with("\\shell\\open\\command") {
            if let Some((_, d)) = vals.iter().find(|(n, _)| n.is_empty()) {
                cmds.push(d.clone());
            }
        }
    }
    for out in app_paths {
        for (key, vals) in parse_reg_tree(out) {
            // Clés « …\App Paths\programme.exe » seulement
            let Some(exe) = key.rsplit('\\').next() else { continue };
            if !key.to_lowercase().contains("\\app paths\\") || !exe.to_lowercase().ends_with(".exe") {
                continue;
            }
            if let Some((_, d)) = vals.iter().find(|(n, _)| n.is_empty()).filter(|(_, d)| !d.is_empty()) {
                cmds.push(format!("\"{}\" \"%1\"", d.trim_matches('"')));
            }
        }
    }
    cmds
}

/// Toutes les applications, triées par nom. Lent (plusieurs secondes) : dans un fil.
#[cfg(windows)]
pub fn all_apps() -> Vec<WinApp> {
    let apps = reg(&["HKCR\\Applications", "/s"]);
    let hklm = reg(&["HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths", "/s"]);
    let hkcu = reg(&["HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths", "/s"]);
    let mut v = to_apps(all_commands(&apps, &[&hklm, &hkcu]));
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

#[cfg(not(windows))]
pub fn all_apps() -> Vec<WinApp> {
    Vec::new()
}

#[cfg(windows)]
fn reg(args: &[&str]) -> String {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("reg")
        .arg("query")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| console_text(&o.stdout))
        .unwrap_or_default()
}

/// Texte écrit par un outil en ligne de commande (`reg`…). Windows l'écrit dans la
/// page de code OEM (850 en Suisse), pas en UTF-8 : sans conversion, un dossier
/// « kDrive École » devenait « kDrive �cole » et n'était plus trouvé.
#[cfg(windows)]
pub fn console_text(b: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    extern "system" {
        fn GetOEMCP() -> u32;
        fn MultiByteToWideChar(cp: u32, flags: u32, src: *const u8, len: i32, dst: *mut u16, cap: i32) -> i32;
    }
    let len = b.len().min(i32::MAX as usize) as i32;
    // SAFETY : tampons valides, tailles données à Windows
    unsafe {
        let cp = GetOEMCP();
        let n = MultiByteToWideChar(cp, 0, b.as_ptr(), len, std::ptr::null_mut(), 0);
        if n <= 0 {
            return String::from_utf8_lossy(b).into_owned();
        }
        let mut w = vec![0u16; n as usize];
        let n = MultiByteToWideChar(cp, 0, b.as_ptr(), len, w.as_mut_ptr(), n);
        w.truncate(n.max(0) as usize);
        String::from_utf16_lossy(&w)
    }
}

#[cfg(windows)]
fn default_value(key: &str) -> Option<String> {
    parse_reg_values(&reg(&[key, "/ve"])).into_iter().find(|(n, _)| n.is_empty()).map(|(_, d)| d).filter(|d| !d.is_empty())
}

#[cfg(windows)]
fn progid_command(progid: &str) -> Option<String> {
    default_value(&format!("HKCR\\{}\\shell\\open\\command", progid))
}

#[cfg(windows)]
fn exe_command(exe: &str) -> Option<String> {
    default_value(&format!("HKCR\\Applications\\{}\\shell\\open\\command", exe)).or_else(|| {
        let path = default_value(&format!("HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{}", exe))
            .or_else(|| default_value(&format!("HKCU\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{}", exe)))?;
        Some(format!("\"{}\" \"%1\"", path.trim_matches('"')))
    })
}

/// Applications proposées pour une extension : (recommandées, autres).
/// Lent (plusieurs appels à `reg`) : à lancer dans un fil.
#[cfg(windows)]
pub fn candidates(ext: &str) -> (Vec<WinApp>, Vec<WinApp>) {
    let mut cmds: Vec<String> = Vec::new();
    let fe = format!("HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\{}", ext);
    // Choix actuel de l'Explorateur, puis type déclaré pour l'extension
    let mut progids: Vec<String> = Vec::new();
    if let Some(p) = parse_reg_values(&reg(&[&format!("{}\\UserChoice", fe), "/v", "ProgId"])).into_iter().map(|(_, d)| d).next() {
        progids.push(p);
    }
    if let Some(p) = default_value(&format!("HKCR\\{}", ext)) {
        progids.push(p);
    }
    for key in [format!("HKCR\\{}\\OpenWithProgids", ext), format!("{}\\OpenWithProgids", fe)] {
        progids.extend(parse_reg_values(&reg(&[&key])).into_iter().map(|(n, _)| n).filter(|n| !n.is_empty()));
    }
    for p in &progids {
        if let Some(c) = progid_command(p) {
            cmds.push(c);
        }
    }
    // Programmes déjà utilisés pour cette extension
    let mut exes: Vec<String> = Vec::new();
    exes.extend(
        parse_reg_values(&reg(&[&format!("{}\\OpenWithList", fe)]))
            .into_iter()
            .filter(|(n, _)| n.len() == 1)
            .map(|(_, d)| d),
    );
    // Nom complet : c'est celui que `reg` écrit dans sa sortie
    let k = format!("HKEY_CLASSES_ROOT\\{}\\OpenWithList", ext);
    exes.extend(parse_reg_subkeys(&reg(&[&k]), &k));
    for e in exes.iter().filter(|e| e.to_lowercase().ends_with(".exe")) {
        if let Some(c) = exe_command(e) {
            cmds.push(c);
        }
    }
    let recommended = to_apps(cmds);
    // Toujours proposés
    let mut extra = Vec::new();
    for e in ["notepad.exe", "wordpad.exe", "mspaint.exe", "msedge.exe"] {
        if let Some(c) = exe_command(e) {
            extra.push(c);
        }
    }
    let others = to_apps(extra).into_iter().filter(|a| !recommended.iter().any(|r| r.name == a.name)).collect();
    (recommended, others)
}

#[cfg(not(windows))]
pub fn candidates(_ext: &str) -> (Vec<WinApp>, Vec<WinApp>) {
    (Vec::new(), Vec::new())
}

/// Commandes → applications, sans doublon (même programme) ni application du Store
/// (commande vide ou passant par un identifiant AppX, qu'on ne sait pas lancer)
pub fn to_apps(cmds: Vec<String>) -> Vec<WinApp> {
    let mut v: Vec<WinApp> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for c in cmds {
        let c = c.trim().to_string();
        if c.is_empty() || c.contains("AppX") {
            continue;
        }
        let (exe, args) = split_command(&c);
        let key = format!("{}|{}", exe.to_lowercase(), if exe.to_lowercase().ends_with("rundll32.exe") { args.to_lowercase() } else { String::new() });
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        v.push(WinApp { name: app_name(&exe, &args), command: c });
    }
    v
}

// ---------------------------------------------------------------------------
// Lancement et choix d'un programme
// ---------------------------------------------------------------------------

/// Ouvre les fichiers avec l'application (un processus par fichier, comme l'Explorateur)
#[cfg(windows)]
pub fn launch(app: &WinApp, files: &[PathBuf]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    let cmd = expand_env(&app.command, |k| std::env::var(k).ok());
    let (exe, template) = split_command(&cmd);
    for f in files {
        let args = build_args(&template, &f.to_string_lossy());
        std::process::Command::new(&exe).raw_arg(args).spawn().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn launch(_app: &WinApp, _files: &[PathBuf]) -> Result<(), String> {
    Err("Windows".into())
}

/// Application pour un programme choisi à la main
pub fn from_exe(exe: &Path) -> WinApp {
    let s = exe.to_string_lossy();
    WinApp { name: app_name(&s, ""), command: format!("\"{}\" \"%1\"", s) }
}

/// Boîte de Windows pour choisir un programme (.exe). Bloquant : dans un fil.
#[cfg(windows)]
pub fn browse_exe(title: &str) -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = format!(
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8;Add-Type -AssemblyName System.Windows.Forms;\
         $d=New-Object System.Windows.Forms.OpenFileDialog;$d.Title='{}';\
         $d.Filter='*.exe|*.exe';$d.InitialDirectory=$env:ProgramFiles;\
         if($d.ShowDialog() -eq 'OK'){{$d.FileName}}",
        title.replace('\'', "''")
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-STA", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().trim_start_matches('\u{feff}').to_string();
    (!p.is_empty()).then(|| PathBuf::from(p))
}

#[cfg(not(windows))]
pub fn browse_exe(_title: &str) -> Option<PathBuf> {
    None
}

/// Boîte « Ouvrir avec » de Windows (liste complète, applications du Store comprises)
pub fn system_dialog(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("rundll32").arg("shell32.dll,OpenAs_RunDLL").arg(path).spawn();
    }
    #[cfg(not(windows))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn associations_aller_retour() {
        let t = "# test\n.PDF = Adobe Acrobat | \"C:\\Acrobat.exe\" \"%1\"\n.txt=Notepad++|notepad++.exe %1\nmauvais\n";
        let m = parse(t);
        assert_eq!(m.len(), 2);
        assert_eq!(m[".pdf"].name, "Adobe Acrobat");
        assert_eq!(m[".txt"].command, "notepad++.exe %1");
        assert_eq!(parse(&to_text(&m)), m);
    }

    #[test]
    fn extension() {
        assert_eq!(ext_of(Path::new("C:/a/Rapport.PDF")), ".pdf");
        assert_eq!(ext_of(Path::new("Makefile")), "");
    }

    #[test]
    fn commandes() {
        assert_eq!(
            split_command("\"C:\\Program Files\\App\\app.exe\" \"%1\""),
            ("C:\\Program Files\\App\\app.exe".into(), "\"%1\"".into())
        );
        assert_eq!(
            split_command("C:\\Program Files\\Notepad++\\notepad++.exe %1"),
            ("C:\\Program Files\\Notepad++\\notepad++.exe".into(), "%1".into())
        );
        assert_eq!(split_command("notepad.exe"), ("notepad.exe".into(), "".into()));
        assert_eq!(build_args("\"%1\"", "C:\\a b.txt"), "\"C:\\a b.txt\"");
        assert_eq!(build_args("/n %1 %*", "C:\\a.txt"), "/n \"C:\\a.txt\"");
        assert_eq!(build_args("", "C:\\a.txt"), "\"C:\\a.txt\"");
        assert_eq!(build_args("/edit", "C:\\a.txt"), "/edit \"C:\\a.txt\"");
        let env = |k: &str| (k == "SystemRoot").then(|| "C:\\Windows".to_string());
        assert_eq!(expand_env("%SystemRoot%\\notepad.exe %1", env), "C:\\Windows\\notepad.exe %1");
        assert_eq!(expand_env("100% %INCONNU%", env), "100% %INCONNU%");
    }

    #[test]
    fn noms() {
        assert_eq!(app_name("C:\\Office\\WINWORD.EXE", ""), "Microsoft Word");
        assert_eq!(app_name("C:\\Outils\\monapp.exe", ""), "Monapp");
        assert_eq!(
            app_name("C:\\Windows\\System32\\rundll32.exe", "\"C:\\Program Files\\Windows Photo Viewer\\PhotoViewer.dll\", ImageView_Fullscreen %1"),
            "Visionneuse de photos Windows"
        );
    }

    #[test]
    fn toutes_les_applications() {
        let apps = "\r\nHKEY_CLASSES_ROOT\\Applications\\notepad++.exe\r\n    FriendlyAppName    REG_SZ    Notepad++\r\n\r\n\
            HKEY_CLASSES_ROOT\\Applications\\notepad++.exe\\shell\\open\\command\r\n    (Standard)    REG_SZ    \"C:\\N\\notepad++.exe\" \"%1\"\r\n\r\n\
            HKEY_CLASSES_ROOT\\Applications\\vide.exe\\shell\\open\\command\r\n";
        let paths = "\r\nHKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\WINWORD.EXE\r\n    (Default)    REG_SZ    C:\\Office\\WINWORD.EXE\r\n    Path    REG_SZ    C:\\Office\\\r\n\r\n\
            HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\WINWORD.EXE\\SupportedProtocols\r\n    mailto    REG_SZ    \r\n";
        let tree = parse_reg_tree(paths);
        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0].1.len(), 2);
        let cmds = all_commands(apps, &[paths]);
        assert_eq!(cmds, vec!["\"C:\\N\\notepad++.exe\" \"%1\"".to_string(), "\"C:\\Office\\WINWORD.EXE\" \"%1\"".to_string()]);
        let v = to_apps(cmds);
        assert_eq!(v[1].name, "Microsoft Word");
    }

    #[test]
    fn registre() {
        let out = "\r\nHKEY_CLASSES_ROOT\\.pdf\r\n    (Standard)    REG_SZ    AcroExch.Document.DC\r\n    Content Type    REG_SZ    application/pdf\r\n\r\nHKEY_CLASSES_ROOT\\.pdf\\OpenWithList\r\n";
        let v = parse_reg_values(out);
        assert_eq!(v[0], ("".into(), "AcroExch.Document.DC".into()));
        assert_eq!(v[1], ("Content Type".into(), "application/pdf".into()));
        assert_eq!(parse_reg_subkeys(out, "HKEY_CLASSES_ROOT\\.pdf"), vec!["OpenWithList".to_string()]);
        let apps = to_apps(vec![
            "\"C:\\A\\Acrobat.exe\" \"%1\"".into(),
            "\"C:\\A\\Acrobat.exe\" /n \"%1\"".into(),
            "".into(),
            "C:\\Windows\\notepad.exe %1".into(),
        ]);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "Adobe Acrobat");
    }
}
