//! Applications installées et associations de types de fichiers (norme freedesktop),
//! lues directement dans les mêmes fichiers que GLib : raccourcis .desktop,
//! mimeinfo.cache et mimeapps.list. Lancement avec `gio launch`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::desktop::{config_home, data_home, parse_ini, set_mime_default};

#[derive(Clone, Debug, PartialEq)]
pub struct AppInfo {
    /// Identifiant, par ex. « org.gnome.Papers.desktop »
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub path: PathBuf,
}

/// Applications pour un fichier : celle par défaut et les autres possibles
#[derive(Clone, Debug, Default)]
pub struct OpenWith {
    pub mime: String,
    pub default: Option<AppInfo>,
    pub others: Vec<AppInfo>,
}

pub fn app_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = data_home() {
        v.push(d.join("applications"));
    }
    let dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in dirs.split(':').filter(|d| !d.is_empty()) {
        v.push(Path::new(d).join("applications"));
    }
    for extra in ["/var/lib/flatpak/exports/share/applications"] {
        v.push(PathBuf::from(extra));
    }
    if let Some(d) = data_home() {
        v.push(d.join("flatpak/exports/share/applications"));
    }
    let mut seen = Vec::new();
    v.retain(|p| {
        let keep = !seen.contains(p);
        seen.push(p.clone());
        keep
    });
    v
}

/// Nom localisé : Name[fr_CH], puis Name[fr], puis Name
fn localized(m: &HashMap<String, String>, key: &str, lang: &str) -> Option<String> {
    let full = lang.split('.').next().unwrap_or("");
    let short = full.split('_').next().unwrap_or("");
    [format!("{key}[{full}]"), format!("{key}[{short}]"), key.to_string()]
        .iter()
        .find_map(|k| m.get(k).filter(|v| !v.is_empty()).cloned())
}

pub fn parse_desktop(text: &str, id: &str, path: &Path, lang: &str) -> Option<(AppInfo, Vec<String>)> {
    let ini = parse_ini(text);
    let m = ini.get("Desktop Entry")?;
    if m.get("Type").map(|t| t != "Application").unwrap_or(false) {
        return None;
    }
    if m.get("Hidden").map(|v| v == "true").unwrap_or(false) || !m.contains_key("Exec") {
        return None;
    }
    let name = localized(m, "Name", lang)?;
    let mimes = m
        .get("MimeType")
        .map(|v| v.split(';').filter(|s| !s.is_empty()).map(String::from).collect())
        .unwrap_or_default();
    let info = AppInfo { id: id.to_string(), name, icon: m.get("Icon").cloned(), path: path.to_path_buf() };
    Some((info, mimes))
}

fn lang() -> String {
    std::env::var("LC_MESSAGES")
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_else(|_| "fr_CH.UTF-8".into())
}

/// Index de toutes les applications visibles dans les menus, par identifiant
pub struct AppIndex {
    pub apps: HashMap<String, AppInfo>,
    /// type MIME -> applications qui le déclarent
    pub by_mime: HashMap<String, Vec<String>>,
    pub no_display: Vec<String>,
}

impl AppIndex {
    pub fn build(dirs: &[PathBuf]) -> AppIndex {
        let lang = lang();
        let mut apps = HashMap::new();
        let mut by_mime: HashMap<String, Vec<String>> = HashMap::new();
        let mut no_display = Vec::new();
        for dir in dirs {
            let Ok(rd) = std::fs::read_dir(dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().map(|x| x != "desktop").unwrap_or(true) {
                    continue;
                }
                let id = e.file_name().to_string_lossy().into_owned();
                // Le premier dossier gagne (l'utilisateur avant le système)
                if apps.contains_key(&id) || no_display.contains(&id) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&p) else { continue };
                let hidden = text.lines().any(|l| l.trim() == "NoDisplay=true");
                if let Some((info, mimes)) = parse_desktop(&text, &id, &p, &lang) {
                    for m in mimes {
                        by_mime.entry(m).or_default().push(id.clone());
                    }
                    if hidden {
                        no_display.push(id.clone());
                    }
                    apps.insert(id, info);
                }
            }
        }
        AppIndex { apps, by_mime, no_display }
    }

    /// Applications à proposer dans « Ouvrir avec une autre application »
    pub fn visible(&self) -> Vec<AppInfo> {
        let mut v: Vec<AppInfo> = self
            .apps
            .values()
            .filter(|a| !self.no_display.contains(&a.id))
            .cloned()
            .collect();
        v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        v
    }
}

/// Fichiers mimeapps.list, du plus prioritaire au moins prioritaire
pub fn mimeapps_files() -> Vec<PathBuf> {
    let mut v = Vec::new();
    let desktops: Vec<String> = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect();
    let mut push_dir = |d: PathBuf| {
        for de in &desktops {
            v.push(d.join(format!("{de}-mimeapps.list")));
        }
        v.push(d.join("mimeapps.list"));
    };
    if let Some(c) = config_home() {
        push_dir(c);
    }
    push_dir(PathBuf::from("/etc/xdg"));
    for d in app_dirs() {
        push_dir(d);
    }
    v
}

/// Associations lues : (par défaut, ajoutées, retirées) pour un type
pub fn associations(texts: &[String], mime: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut def, mut added, mut removed) = (Vec::new(), Vec::new(), Vec::new());
    for t in texts {
        let ini = parse_ini(t);
        let get = |sec: &str| -> Vec<String> {
            ini.get(sec)
                .and_then(|m| m.get(mime))
                .map(|v| v.split(';').filter(|s| !s.is_empty()).map(String::from).collect())
                .unwrap_or_default()
        };
        def.extend(get("Default Applications"));
        added.extend(get("Added Associations"));
        removed.extend(get("Removed Associations"));
    }
    (def, added, removed)
}

/// Types parents courants (un .docx peut s'ouvrir avec une application « zip », etc.)
fn parents(mime: &str) -> Vec<&'static str> {
    let mut v = Vec::new();
    if mime.starts_with("text/") {
        v.push("text/plain");
    }
    v.push("application/octet-stream");
    v
}

/// Applications pour un type, dans l'ordre de GNOME
pub fn open_with(index: &AppIndex, mime: &str, mimeapps: &[String]) -> OpenWith {
    let mut chain = vec![mime.to_string()];
    chain.extend(parents(mime).into_iter().map(String::from).filter(|m| m != mime));

    let mut default = None;
    let mut ordered: Vec<String> = Vec::new();
    for m in &chain {
        let (def, added, removed) = associations(mimeapps, m);
        if default.is_none() {
            default = def.iter().find(|id| index.apps.contains_key(*id)).cloned();
        }
        for id in added.iter().chain(index.by_mime.get(m).into_iter().flatten()) {
            if !removed.contains(id) && index.apps.contains_key(id) && !ordered.contains(id) {
                ordered.push(id.clone());
            }
        }
    }
    let default = default.or_else(|| ordered.first().cloned());
    let others = ordered
        .into_iter()
        .filter(|id| Some(id) != default.as_ref())
        .filter_map(|id| index.apps.get(&id).cloned())
        .collect();
    OpenWith {
        mime: mime.to_string(),
        default: default.and_then(|id| index.apps.get(&id).cloned()),
        others,
    }
}

pub fn read_mimeapps() -> Vec<String> {
    mimeapps_files().iter().filter_map(|p| std::fs::read_to_string(p).ok()).collect()
}

/// Type MIME d'un fichier, comme le voit GNOME (gio), sinon d'après l'extension
pub fn content_type(path: &Path) -> String {
    let out = Command::new("gio")
        .env("LC_ALL", "C")
        .args(["info", "-a", "standard::content-type"])
        .arg(path)
        .output();
    if let Ok(o) = out {
        if let Some(t) = parse_content_type(&String::from_utf8_lossy(&o.stdout)) {
            return t;
        }
    }
    mime_from_extension(path)
}

pub fn parse_content_type(info: &str) -> Option<String> {
    info.lines()
        .find_map(|l| l.trim().strip_prefix("standard::content-type:"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn mime_from_extension(path: &Path) -> String {
    if path.is_dir() {
        return "inode/directory".into();
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "html" | "htm" => "text/html",
        "csv" => "text/csv",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "sh" => "application/x-shellscript",
        _ => "application/octet-stream",
    }
    .to_string()
}

/// Commande lancée pour l'utilisateur, sans les variables de l'AppImage d'Arbora :
/// une autre AppImage lancée avec APPDIR ou APPIMAGE hérités se trompe de dossier
pub fn user_command(prog: &str) -> Command {
    let mut c = Command::new(prog);
    for v in ["APPIMAGE", "APPDIR", "ARGV0", "OWD"] {
        c.env_remove(v);
    }
    c
}

/// Lance la commande et attend son verdict, au plus `limit` : `gio launch` et
/// `gio open` rendent la main dès que l'application est partie. Au-delà, on la
/// laisse tourner (un fil attend sa fin, pour ne pas laisser de processus zombie).
fn run_checked(mut cmd: Command, limit: std::time::Duration) -> Result<(), String> {
    use std::process::Stdio;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut err);
                }
                let err = err.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("").trim().to_string();
                return Err(if err.is_empty() { status.to_string() } else { err });
            }
            Ok(None) if start.elapsed() < limit => std::thread::sleep(std::time::Duration::from_millis(50)),
            Ok(None) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Ouvre des fichiers avec une application donnée (gio gère Flatpak et les
/// terminaux). Bloquant quelques instants : vérifie que le lancement a réussi.
pub fn launch(app: &AppInfo, files: &[PathBuf]) -> Result<(), String> {
    let mut c = user_command("gio");
    c.arg("launch").arg(&app.path).args(files);
    run_checked(c, std::time::Duration::from_secs(8))
}

/// Raccourci .desktop pour une commande saisie dans « Ouvrir avec » :
/// (identifiant, nom affiché, contenu du fichier)
pub fn custom_entry(cmd: &str, mime: &str) -> (String, String, String) {
    let cmd = cmd.replace(['\n', '\r'], " ");
    let cmd = cmd.trim();
    let prog = cmd.split_whitespace().next().unwrap_or("commande");
    let name = Path::new(prog).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| prog.to_string());
    let slug: String = cmd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug: String = slug.chars().take(40).collect();
    let id = format!("arbora-{}.desktop", if slug.is_empty() { "commande".to_string() } else { slug });
    // Le fichier à la fin, sauf si la commande dit déjà où le mettre
    let exec = if ["%f", "%F", "%u", "%U"].iter().any(|k| cmd.contains(k)) { cmd.to_string() } else { format!("{cmd} %f") };
    let mime_line = if mime.is_empty() { String::new() } else { format!("MimeType={mime};\n") };
    let text = format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n{mime_line}NoDisplay=true\nTerminal=false\nX-Arbora-Commande=true\n"
    );
    (id, name, text)
}

/// Crée (ou remplace) le raccourci personnel d'une commande et rend l'application
pub fn custom_app(cmd: &str, mime: &str) -> Result<AppInfo, String> {
    let (id, name, text) = custom_entry(cmd, mime);
    let dir = data_home().ok_or_else(|| "~/.local/share".to_string())?.join("applications");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(&id);
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    Ok(AppInfo { id, name, icon: None, path })
}

/// Pourquoi un fichier n'a pas pu être ouvert
#[derive(Debug, PartialEq)]
pub enum OpenError {
    /// Aucune application connue pour ce type (type MIME)
    NoApp(String),
    /// L'application n'a pas démarré
    Failed(String),
}

/// Ouvre un fichier avec son application par défaut, en vérifiant le résultat.
/// Avec la liste des applications : la même que GNOME Fichiers (mimeapps.list),
/// lancée par `gio launch`. Sans elle (pas encore chargée) : `gio open`, puis
/// `xdg-open`. Bloquant : à appeler dans un fil.
pub fn open_checked(index: Option<&AppIndex>, file: &Path) -> Result<(), OpenError> {
    if let Some(index) = index {
        let mime = content_type(file);
        let ow = open_with(index, &mime, &read_mimeapps());
        return match ow.default {
            Some(app) => launch(&app, &[file.to_path_buf()]).map_err(OpenError::Failed),
            None => Err(OpenError::NoApp(mime)),
        };
    }
    let secs = std::time::Duration::from_secs(8);
    let mut gio = user_command("gio");
    gio.arg("open").arg(file);
    run_checked(gio, secs).or_else(|_| {
        let mut x = user_command("xdg-open");
        x.arg(file);
        run_checked(x, secs)
    })
    .map_err(OpenError::Failed)
}

/// « Toujours utiliser pour ce type de fichier »
pub fn set_default(mime: &str, app_id: &str) -> std::io::Result<()> {
    let f = config_home()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "configuration"))?
        .join("mimeapps.list");
    let old = std::fs::read_to_string(&f).unwrap_or_default();
    std::fs::write(f, set_mime_default(&old, mime, app_id))
}

// ---------------------------------------------------------------------------
// Terminal
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub struct Terminal {
    pub name: String,
    /// Programme (chemin complet quand il a été trouvé hors du PATH)
    pub program: String,
    /// Arguments ; « %d » est remplacé par le dossier. Sans « %d », le terminal
    /// s'ouvre simplement dans le dossier courant du processus.
    pub args: Vec<String>,
}

/// (programme, nom affiché, arguments avec %d, identifiant Flatpak éventuel)
#[cfg(not(any(windows, target_os = "macos")))]
const TERMINALS: &[(&str, &str, &str, &str)] = &[
    ("ghostty", "Ghostty", "--working-directory=%d", "com.mitchellh.ghostty"),
    ("ptyxis", "Ptyxis", "--new-window --working-directory %d", "app.devsuite.Ptyxis"),
    ("kgx", "Console", "--working-directory %d", "org.gnome.Console"),
    ("gnome-terminal", "Terminal GNOME", "--working-directory=%d", ""),
    ("konsole", "Konsole", "--workdir %d", "org.kde.konsole"),
    ("kitty", "kitty", "--directory %d", ""),
    ("alacritty", "Alacritty", "--working-directory %d", "org.alacritty.Alacritty"),
    ("wezterm", "WezTerm", "start --cwd %d", "org.wezfurlong.wezterm"),
    ("foot", "foot", "--working-directory=%d", ""),
    ("xfce4-terminal", "Terminal Xfce", "--working-directory=%d", ""),
    ("tilix", "Tilix", "--working-directory=%d", "com.gexperts.Tilix"),
    ("blackbox", "Black Box", "--working-directory %d", "com.raggesilver.BlackBox"),
    ("xterm", "XTerm", "", ""),
];

#[cfg(windows)]
const TERMINALS: &[(&str, &str, &str, &str)] = &[
    ("wt", "Terminal Windows", "-d %d", ""),
    ("pwsh", "PowerShell 7", "", ""),
    ("powershell", "Windows PowerShell", "", ""),
    ("cmd", "Invite de commandes", "", ""),
];

#[cfg(target_os = "macos")]
const TERMINALS: &[(&str, &str, &str, &str)] = &[
    ("ghostty", "Ghostty", "--working-directory=%d", ""),
    ("iTerm", "iTerm2", "", ""),
    ("Terminal", "Terminal", "", ""),
];

/// Dossiers où chercher un programme en plus du PATH. Lancée depuis le menu des
/// applications, une AppImage n'a souvent pas Homebrew ni ~/.local/bin dans son PATH.
fn program_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(h) = std::env::var_os("HOME").map(PathBuf::from) {
        v.push(h.join(".local/bin"));
        v.push(h.join(".cargo/bin"));
    }
    v.push(PathBuf::from("/home/linuxbrew/.linuxbrew/bin"));
    v.push(PathBuf::from("/usr/local/bin"));
    v
}

/// Chemin d'un programme, ou None s'il n'est pas installé
pub fn find_program(prog: &str) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        // Applications du Mac : lancées avec « open -a »
        let app = PathBuf::from(format!("/Applications/{prog}.app"));
        let sys = PathBuf::from(format!("/System/Applications/Utilities/{prog}.app"));
        return [app, sys].into_iter().find(|p| p.exists());
    }
    let names: Vec<String> = if cfg!(windows) { vec![format!("{prog}.exe")] } else { vec![prog.to_string()] };
    for d in program_dirs() {
        for n in &names {
            let p = d.join(n);
            // symlink_metadata : les alias d'applications de Windows (wt.exe) sont des
            // liens spéciaux que is_file() ne suit pas
            if std::fs::symlink_metadata(&p).map(|m| !m.is_dir()).unwrap_or(false) {
                return Some(p);
            }
        }
    }
    None
}

/// Exports Flatpak : un terminal installé par Flatpak se lance par son identifiant
fn find_flatpak(id: &str) -> Option<PathBuf> {
    if id.is_empty() || !cfg!(target_os = "linux") {
        return None;
    }
    let mut dirs_ = vec![PathBuf::from("/var/lib/flatpak/exports/bin")];
    if let Some(d) = data_home() {
        dirs_.push(d.join("flatpak/exports/bin"));
    }
    dirs_.into_iter().map(|d| d.join(id)).find(|p| p.exists())
}

fn split_args(s: &str) -> Vec<String> {
    // Découpe simple, avec guillemets "..." ou '...' pour les espaces
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() || any {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            (None, c) => cur.push(c),
        }
    }
    if !cur.is_empty() || any {
        out.push(cur);
    }
    out
}

/// Tous les terminaux installés, dans l'ordre de préférence de la liste
pub fn installed_terminals() -> Vec<Terminal> {
    TERMINALS
        .iter()
        .filter_map(|(prog, name, args, flatpak)| {
            let program = find_program(prog).or_else(|| find_flatpak(flatpak))?;
            let program = if cfg!(target_os = "macos") { "open".to_string() } else { program.to_string_lossy().into_owned() };
            let mut args = split_args(args);
            if cfg!(target_os = "macos") {
                args = vec!["-a".into(), prog.to_string(), "%d".into()];
            }
            Some(Terminal { name: label(name).to_string(), program, args })
        })
        .collect()
}

/// (identifiant, nom affiché) des terminaux connus sur ce système
pub fn terminal_ids() -> Vec<(&'static str, &'static str)> {
    TERMINALS.iter().map(|t| (t.0, label(t.1))).collect()
}

/// Nom affiché d'un terminal, traduit quand il a un nom commun (« Terminal GNOME »)
fn label(name: &'static str) -> &'static str {
    match name {
        "Terminal GNOME" => t!("Terminal GNOME"),
        "Terminal Xfce" => t!("Terminal Xfce"),
        "Terminal Windows" => t!("Terminal Windows"),
        "Invite de commandes" => t!("Invite de commandes"),
        _ => name,
    }
}

/// Terminal choisi dans les Préférences : identifiant d'un terminal connu (« ghostty »),
/// commande personnalisée, ou choix automatique quand `choice` est vide.
pub fn terminal_for(choice: &str, custom: &str) -> Option<Terminal> {
    match choice {
        "" => terminal(),
        "custom" => custom_terminal(custom),
        id => {
            let name = TERMINALS.iter().find(|t| t.0 == id).map(|t| t.1)?;
            installed_terminals().into_iter().find(|t| t.name == name).or_else(terminal)
        }
    }
}

/// Commande saisie par l'utilisateur, par exemple
/// « flatpak run com.mitchellh.ghostty --working-directory=%d »
pub fn custom_terminal(cmd: &str) -> Option<Terminal> {
    let mut parts = split_args(cmd).into_iter();
    let program = parts.next().filter(|p| !p.is_empty())?;
    let name = Path::new(&program).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| program.clone());
    // Un programme sans chemin est cherché aussi hors du PATH (Homebrew…)
    let resolved = if program.contains('/') || program.contains('\\') {
        program
    } else {
        find_program(&program).map(|p| p.to_string_lossy().into_owned()).unwrap_or(program)
    };
    Some(Terminal { name, program: resolved, args: parts.collect() })
}

/// Terminal préféré : ~/.config/xdg-terminals.list d'abord, sinon le premier installé
pub fn terminal() -> Option<Terminal> {
    let preferred: Vec<String> = config_home()
        .and_then(|c| std::fs::read_to_string(c.join("xdg-terminals.list")).ok())
        .map(|t| {
            t.lines()
                .map(|l| l.trim().to_lowercase())
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .collect()
        })
        .unwrap_or_default();
    let installed = installed_terminals();
    let wanted = TERMINALS.iter().find(|(prog, _, _, flatpak)| {
        preferred.iter().any(|p| p.contains(&prog.to_lowercase()) || (!flatpak.is_empty() && p.contains(&flatpak.to_lowercase())))
    });
    wanted
        .and_then(|w| installed.iter().find(|t| t.name == w.1).cloned())
        .or_else(|| installed.into_iter().next())
}

pub fn open_terminal(t: &Terminal, dir: &Path) -> Result<(), String> {
    let d = dir.to_string_lossy();
    let args: Vec<String> = t.args.iter().map(|a| a.replace("%d", &d)).collect();
    Command::new(&t.program)
        .args(&args)
        .current_dir(dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idx() -> AppIndex {
        let mut apps = HashMap::new();
        let mut by_mime: HashMap<String, Vec<String>> = HashMap::new();
        for (id, name, mimes) in [
            ("org.gnome.Papers.desktop", "Papers", "application/pdf;"),
            ("org.gnome.TextEditor.desktop", "Éditeur de texte", "text/plain;"),
            ("firefox.desktop", "Firefox", "application/pdf;text/html;"),
        ] {
            apps.insert(id.to_string(), AppInfo { id: id.into(), name: name.into(), icon: None, path: PathBuf::from(id) });
            for m in mimes.split(';').filter(|s| !s.is_empty()) {
                by_mime.entry(m.into()).or_default().push(id.into());
            }
        }
        AppIndex { apps, by_mime, no_display: vec![] }
    }

    #[test]
    fn desktop() {
        let t = "[Desktop Entry]\nType=Application\nName=Document Viewer\nName[fr]=Visionneuse de documents\nExec=papers %U\nIcon=org.gnome.Papers\nMimeType=application/pdf;image/tiff;\n[Desktop Action new]\nName=Nouvelle\n";
        let (a, m) = parse_desktop(t, "org.gnome.Papers.desktop", Path::new("/x"), "fr_CH.UTF-8").unwrap();
        assert_eq!(a.name, "Visionneuse de documents");
        assert_eq!(a.icon.as_deref(), Some("org.gnome.Papers"));
        assert_eq!(m, vec!["application/pdf", "image/tiff"]);
        assert!(parse_desktop("[Desktop Entry]\nType=Link\nName=x\nExec=y\n", "a", Path::new("/x"), "fr").is_none());
    }

    #[test]
    fn associations_pdf() {
        let i = idx();
        // Sans réglage : premier déclaré
        let o = open_with(&i, "application/pdf", &[]);
        assert_eq!(o.default.unwrap().id, "org.gnome.Papers.desktop");
        assert_eq!(o.others.len(), 1);
        // Réglage de l'utilisateur prioritaire
        let user = "[Default Applications]\napplication/pdf=firefox.desktop;\n".to_string();
        let o = open_with(&i, "application/pdf", &[user]);
        assert_eq!(o.default.unwrap().id, "firefox.desktop");
        assert_eq!(o.others[0].id, "org.gnome.Papers.desktop");
        // Type texte : hérite de text/plain
        let o = open_with(&i, "text/markdown", &[]);
        assert_eq!(o.default.unwrap().id, "org.gnome.TextEditor.desktop");
        // Association retirée
        let rm = "[Removed Associations]\napplication/pdf=firefox.desktop;\n".to_string();
        let o = open_with(&i, "application/pdf", &[rm]);
        assert!(o.others.is_empty());
    }

    #[test]
    fn commande_personnelle() {
        let (id, name, text) = custom_entry("/opt/outils/Mon Éditeur --nouveau", "text/markdown");
        assert_eq!(id, "arbora-opt-outils-mon-diteur-nouveau.desktop");
        assert_eq!(name, "Mon");
        assert!(text.contains("Exec=/opt/outils/Mon Éditeur --nouveau %f\n"));
        assert!(text.contains("MimeType=text/markdown;\n"));
        assert!(text.contains("NoDisplay=true"));
        // Emplacement du fichier déjà indiqué : rien n'est ajouté
        let (_, name, text) = custom_entry("gimp %U", "");
        assert_eq!(name, "gimp");
        assert!(text.contains("Exec=gimp %U\n"));
        assert!(!text.contains("MimeType"));
        // Le raccourci se relit comme une application
        let (info, mimes) = parse_desktop(&custom_entry("geany", "text/plain").2, "x.desktop", Path::new("/x.desktop"), "fr").unwrap();
        assert_eq!(info.name, "geany");
        assert_eq!(mimes, vec!["text/plain".to_string()]);
    }

    #[test]
    fn type_gio() {
        let info = "uri: file:///etc/hostname\nattributes:\n  standard::content-type: text/plain\n";
        assert_eq!(parse_content_type(info).as_deref(), Some("text/plain"));
        assert_eq!(mime_from_extension(Path::new("a/b.DOCX")), "application/vnd.openxmlformats-officedocument.wordprocessingml.document");
    }

    #[test]
    fn options_terminal() {
        let t = Terminal { name: "Ghostty".into(), program: "echo".into(), args: vec!["--working-directory=%d".into()] };
        assert!(open_terminal(&t, Path::new("/tmp")).is_ok());
        let c = custom_terminal("flatpak run 'com.example.Term' --dir=%d").unwrap();
        assert_eq!(c.args, ["run", "com.example.Term", "--dir=%d"]);
        assert_eq!(c.name, "flatpak");
        assert!(custom_terminal("  ").is_none());
        assert_eq!(split_args(r#"a "b c" ''"#), ["a", "b c", ""]);
        // Sur cette machine, « sh » est trouvé avec son chemin complet
        assert!(find_program("sh").map_or(false, |p| p.is_absolute()));
    }

    #[test]
    fn vraie_machine() {
        // Sur cette machine : l'index se construit et trouve au moins LibreOffice
        let i = AppIndex::build(&app_dirs());
        if i.apps.contains_key("libreoffice-calc.desktop") {
            let o = open_with(&i, "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", &read_mimeapps());
            assert!(o.default.is_some() || !o.others.is_empty());
        }
    }
}
