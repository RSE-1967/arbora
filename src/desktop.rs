//! Tout ce qui dépend du système hôte, sans aucune crate externe :
//! détection du bureau, lecture des réglages KDE, Windows et macOS,
//! index des thèmes d'icônes freedesktop, intégration comme gestionnaire par défaut.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub type Rgb = (u8, u8, u8);

// ===========================================================================
// Bureau
// ===========================================================================

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Desktop {
    Gnome,
    Kde,
    OtherLinux,
    Windows,
    MacOs,
}

impl Desktop {
    pub fn detect() -> Desktop {
        if cfg!(target_os = "windows") {
            return Desktop::Windows;
        }
        if cfg!(target_os = "macos") {
            return Desktop::MacOs;
        }
        let env = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()
            + ":"
            + &std::env::var("DESKTOP_SESSION").unwrap_or_default();
        Desktop::from_env(&env)
    }

    pub fn from_env(env: &str) -> Desktop {
        let e = env.to_lowercase();
        if e.contains("kde") || e.contains("plasma") {
            Desktop::Kde
        } else if e.contains("gnome") || e.contains("unity") || e.contains("budgie") || e.contains("pantheon") {
            Desktop::Gnome
        } else {
            Desktop::OtherLinux
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Desktop::Gnome => "GNOME",
            Desktop::Kde => "KDE Plasma",
            Desktop::OtherLinux => "Linux",
            Desktop::Windows => "Windows",
            Desktop::MacOs => "macOS",
        }
    }
}

// ===========================================================================
// KDE : ~/.config/kdeglobals
// ===========================================================================

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KdeTheme {
    pub window_bg: Option<Rgb>,
    pub window_fg: Option<Rgb>,
    pub view_bg: Option<Rgb>,
    pub header_bg: Option<Rgb>,
    pub selection_bg: Option<Rgb>,
    pub accent: Option<Rgb>,
    pub icon_theme: Option<String>,
    pub color_scheme: Option<String>,
    pub font: Option<String>,
}

fn parse_rgb_list(v: &str) -> Option<Rgb> {
    let p: Vec<u8> = v.split(',').filter_map(|x| x.trim().parse::<u8>().ok()).collect();
    if p.len() >= 3 {
        Some((p[0], p[1], p[2]))
    } else {
        None
    }
}

/// Lit un fichier .ini : section -> (clé -> valeur)
pub fn parse_ini(text: &str) -> HashMap<String, HashMap<String, String>> {
    let mut out: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') || l.starts_with(';') {
            continue;
        }
        if l.starts_with('[') && l.ends_with(']') {
            section = l[1..l.len() - 1].to_string();
            continue;
        }
        if let Some((k, v)) = l.split_once('=') {
            out.entry(section.clone()).or_default().insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    out
}

pub fn parse_kdeglobals(text: &str) -> KdeTheme {
    let ini = parse_ini(text);
    let get = |s: &str, k: &str| ini.get(s).and_then(|m| m.get(k)).cloned();
    KdeTheme {
        window_bg: get("Colors:Window", "BackgroundNormal").as_deref().and_then(parse_rgb_list),
        window_fg: get("Colors:Window", "ForegroundNormal").as_deref().and_then(parse_rgb_list),
        view_bg: get("Colors:View", "BackgroundNormal").as_deref().and_then(parse_rgb_list),
        header_bg: get("Colors:Header", "BackgroundNormal").as_deref().and_then(parse_rgb_list),
        selection_bg: get("Colors:Selection", "BackgroundNormal").as_deref().and_then(parse_rgb_list),
        accent: get("General", "AccentColor").as_deref().and_then(parse_rgb_list),
        icon_theme: get("Icons", "Theme"),
        color_scheme: get("General", "ColorScheme"),
        font: get("General", "font").map(|f| f.split(',').next().unwrap_or("").to_string()),
    }
}

impl KdeTheme {
    pub fn load() -> Option<KdeTheme> {
        let path = config_home()?.join("kdeglobals");
        fs::read_to_string(path).ok().map(|t| parse_kdeglobals(&t))
    }

    pub fn is_dark(&self) -> Option<bool> {
        if let Some((r, g, b)) = self.window_bg {
            let lum = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
            return Some(lum < 128.0);
        }
        self.color_scheme.as_ref().map(|s| s.to_lowercase().contains("dark"))
    }
}

// ===========================================================================
// Windows : registre (via la commande reg, aucune dépendance)
// ===========================================================================

/// Extrait la valeur d'une ligne « Nom    REG_DWORD    0x1 » renvoyée par `reg query`.
pub fn parse_reg_dword(output: &str) -> Option<u32> {
    for line in output.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if let Some(i) = parts.iter().position(|p| *p == "REG_DWORD") {
            let v = parts.get(i + 1)?;
            let v = v.trim_start_matches("0x").trim_start_matches("0X");
            return u32::from_str_radix(v, 16).ok();
        }
    }
    None
}

/// AccentColor du registre : format 0xAABBGGRR
pub fn windows_accent(abgr: u32) -> Rgb {
    ((abgr & 0xff) as u8, ((abgr >> 8) & 0xff) as u8, ((abgr >> 16) & 0xff) as u8)
}

#[cfg(target_os = "windows")]
fn reg_query(key: &str, value: &str) -> Option<u32> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("reg")
        .args(["query", key, "/v", value])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    parse_reg_dword(&String::from_utf8_lossy(&out.stdout))
}

/// (mode sombre, couleur d'accent) de Windows 10/11
#[cfg(target_os = "windows")]
pub fn windows_prefs() -> (Option<bool>, Option<Rgb>) {
    let light = reg_query(
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    );
    let accent = reg_query(r"HKCU\Software\Microsoft\Windows\DWM", "AccentColor").map(windows_accent);
    (light.map(|v| v == 0), accent)
}

// ===========================================================================
// macOS : préférences globales (commande defaults)
// ===========================================================================

pub fn mac_accent(index: Option<i32>) -> Rgb {
    match index {
        Some(-1) => (0x8c, 0x8c, 0x8c),
        Some(0) => (0xff, 0x52, 0x57),
        Some(1) => (0xf7, 0x82, 0x1b),
        Some(2) => (0xff, 0xc6, 0x00),
        Some(3) => (0x62, 0xba, 0x46),
        Some(5) => (0xa5, 0x50, 0xa7),
        Some(6) => (0xf7, 0x4f, 0x9e),
        _ => (0x00, 0x7a, 0xff),
    }
}

#[cfg(target_os = "macos")]
pub fn mac_prefs() -> (Option<bool>, Option<Rgb>) {
    let read = |k: &str| {
        std::process::Command::new("defaults")
            .args(["read", "-g", k])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let dark = Some(read("AppleInterfaceStyle").map(|s| s == "Dark").unwrap_or(false));
    let accent = read("AppleAccentColor").and_then(|s| s.parse::<i32>().ok());
    (dark, Some(mac_accent(accent)))
}

// ===========================================================================
// Thèmes d'icônes freedesktop (Linux)
// ===========================================================================

pub fn config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".config")))
}

pub fn data_home() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".local/share")))
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub fn icon_roots() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = data_home() {
        v.push(d.join("icons"));
    }
    if let Some(h) = home() {
        v.push(h.join(".icons"));
    }
    let dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in dirs.split(':').filter(|d| !d.is_empty()) {
        v.push(Path::new(d).join("icons"));
    }
    // Systèmes immuables et Flatpak
    v.push(PathBuf::from("/run/host/usr/share/icons"));
    v.dedup();
    v
}

/// Index nom d'icône -> fichier, en suivant l'héritage des thèmes.
#[derive(Default, Debug)]
pub struct IconIndex {
    pub theme: String,
    map: HashMap<String, PathBuf>,
}

/// Plus le score est grand, meilleure est l'icône : SVG d'abord, puis grande taille.
fn icon_score(rel: &Path) -> i32 {
    let mut size = 0;
    for c in rel.components() {
        let s = c.as_os_str().to_string_lossy();
        if s == "scalable" {
            size = size.max(512);
        } else if s.starts_with("symbolic") {
            size = size.max(400);
        } else {
            let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = digits.parse::<i32>() {
                // Au-delà de 256 px, aucun intérêt pour un gestionnaire de fichiers
                size = size.max(n.min(256));
            }
        }
    }
    let svg = rel.extension().map(|e| e == "svg").unwrap_or(false);
    size + if svg { 10_000 } else { 0 }
}

fn walk(dir: &Path, base: &Path, depth: u32, best: &mut HashMap<String, (i32, PathBuf)>, budget: &mut usize) {
    if depth > 4 || *budget == 0 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "cursors" {
            continue;
        }
        let ft = match e.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if ft.is_dir() || (ft.is_symlink() && p.is_dir()) {
            walk(&p, base, depth + 1, best, budget);
        } else if name.ends_with(".svg") || name.ends_with(".png") {
            *budget = budget.saturating_sub(1);
            let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(&name).to_string();
            let rel = p.strip_prefix(base).unwrap_or(&p);
            let score = icon_score(rel);
            match best.get(&stem) {
                Some((s, _)) if *s >= score => {}
                _ => {
                    best.insert(stem, (score, p.clone()));
                }
            }
        }
    }
}

fn find_theme_dirs(roots: &[PathBuf], theme: &str) -> Vec<PathBuf> {
    roots.iter().map(|r| r.join(theme)).filter(|p| p.is_dir()).collect()
}

fn inherits(dirs: &[PathBuf]) -> Vec<String> {
    for d in dirs {
        if let Ok(t) = fs::read_to_string(d.join("index.theme")) {
            let ini = parse_ini(&t);
            if let Some(v) = ini.get("Icon Theme").and_then(|m| m.get("Inherits")) {
                return v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            }
        }
    }
    Vec::new()
}

impl IconIndex {
    pub fn build(theme: &str, roots: &[PathBuf]) -> IconIndex {
        let mut order: Vec<String> = Vec::new();
        let mut queue = vec![theme.to_string()];
        let mut seen = HashSet::new();
        while let Some(t) = queue.first().cloned() {
            queue.remove(0);
            if !seen.insert(t.clone()) || order.len() > 8 {
                continue;
            }
            let dirs = find_theme_dirs(roots, &t);
            if dirs.is_empty() {
                continue;
            }
            order.push(t.clone());
            queue.extend(inherits(&dirs));
        }
        for fallback in ["Adwaita", "breeze", "hicolor"] {
            if !seen.contains(fallback) && !find_theme_dirs(roots, fallback).is_empty() {
                order.push(fallback.to_string());
                seen.insert(fallback.to_string());
            }
        }

        let mut map = HashMap::new();
        let mut budget = 80_000usize;
        for t in &order {
            let mut best: HashMap<String, (i32, PathBuf)> = HashMap::new();
            for d in find_theme_dirs(roots, t) {
                walk(&d, &d, 0, &mut best, &mut budget);
            }
            // Un thème placé plus tôt dans la chaîne garde la priorité
            for (k, (_, p)) in best {
                map.entry(k).or_insert(p);
            }
        }
        IconIndex { theme: theme.to_string(), map }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Premier nom trouvé dans la liste.
    pub fn lookup(&self, names: &[&str]) -> Option<&PathBuf> {
        names.iter().find_map(|n| self.map.get(*n))
    }
}

/// Recolore une icône symbolique (dessinée en gris foncé) dans la couleur du texte.
pub fn recolor_symbolic(svg: &str, hex: &str) -> String {
    let mut s = svg.to_string();
    // Les tracés sans couleur héritent de celle de la racine (noir par défaut sinon)
    if let Some(i) = s.find("<svg") {
        s.insert_str(i + 4, &format!(" fill=\"{hex}\" color=\"{hex}\""));
    }
    s = s.replace("currentColor", hex);
    for c in ["#2e3436", "#2e3434", "#222222", "#241f31", "#474747", "#232629", "#31363b", "#bebebe", "#000000"] {
        s = s.replace(c, hex);
        s = s.replace(&c.to_uppercase(), hex);
    }
    s
}

// ===========================================================================
// URI et intégration comme gestionnaire de fichiers par défaut (Linux)
// ===========================================================================

/// "file:///home/a%20b" -> "/home/a b". Un chemin ordinaire est renvoyé tel quel.
pub fn uri_to_path(s: &str) -> Option<PathBuf> {
    let rest = if let Some(r) = s.strip_prefix("file://") {
        let r = r.strip_prefix("localhost").unwrap_or(r);
        r
    } else if s.contains("://") {
        return None;
    } else {
        return Some(PathBuf::from(s));
    };
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
}

/// Place `mime=desktop_id` dans la section [Default Applications] de mimeapps.list.
pub fn set_mime_default(content: &str, mime: &str, desktop_id: &str) -> String {
    let mut lines: Vec<String> = content.lines().map(String::from).collect();
    let header = lines.iter().position(|l| l.trim() == "[Default Applications]");
    let entry = format!("{}={};", mime, desktop_id);
    match header {
        Some(h) => {
            let end = lines[h + 1..]
                .iter()
                .position(|l| l.trim_start().starts_with('['))
                .map(|p| h + 1 + p)
                .unwrap_or(lines.len());
            let key = format!("{}=", mime);
            match lines[h + 1..end].iter().position(|l| l.trim_start().starts_with(&key)) {
                Some(p) => lines[h + 1 + p] = entry,
                None => lines.insert(h + 1, entry),
            }
        }
        None => {
            if !lines.is_empty() && !lines.last().map(|l| l.is_empty()).unwrap_or(true) {
                lines.push(String::new());
            }
            lines.push("[Default Applications]".into());
            lines.push(entry);
        }
    }
    let mut s = lines.join("\n");
    s.push('\n');
    s
}

/// Identifiant de l'application : nom du raccourci .desktop, de l'icône et de la fenêtre
pub const APP_ID: &str = "arbora";
pub const DESKTOP_ID: &str = "arbora.desktop";
/// Dossier des préférences et des données (~/.config/arbora, ~/.local/share/arbora)
pub const APP_DIR: &str = "arbora";
/// Anciens noms de l'application, du plus récent au plus ancien : « RSE-FS »,
/// puis « Fichiers ». Raccourcis, icônes, épingle du dock et dossiers de réglages
/// sont repris sous le nouveau nom.
const OLD_IDS: &[&str] = &["rse-fs", "fichiers"];
pub const ICON_SVG: &str = include_str!("../packaging/arbora.svg");

/// Icône en PNG à plusieurs tailles, intégrée au programme
pub const ICON_PNGS: [(u32, &[u8]); 7] = [
    (16, include_bytes!("../packaging/icons/arbora-16.png")),
    (32, include_bytes!("../packaging/icons/arbora-32.png")),
    (48, include_bytes!("../packaging/icons/arbora-48.png")),
    (64, include_bytes!("../packaging/icons/arbora-64.png")),
    (128, include_bytes!("../packaging/icons/arbora-128.png")),
    (256, include_bytes!("../packaging/icons/arbora-256.png")),
    (512, include_bytes!("../packaging/icons/arbora-512.png")),
];

/// Installe l'icône dans le thème hicolor de l'utilisateur.
fn install_icons(data: &Path) -> io::Result<()> {
    let base = data.join("icons/hicolor");
    let svg_dir = base.join("scalable/apps");
    fs::create_dir_all(&svg_dir)?;
    write_if_changed(&svg_dir.join(format!("{APP_ID}.svg")), ICON_SVG.as_bytes())?;
    for old in OLD_IDS {
        let _ = fs::remove_file(svg_dir.join(format!("{old}.svg")));
    }
    for (size, png) in ICON_PNGS {
        let dir = base.join(format!("{size}x{size}/apps"));
        fs::create_dir_all(&dir)?;
        write_if_changed(&dir.join(format!("{APP_ID}.png")), png)?;
        for old in OLD_IDS {
            let _ = fs::remove_file(dir.join(format!("{old}.png")));
        }
    }
    Ok(())
}

fn write_if_changed(path: &Path, data: &[u8]) -> io::Result<()> {
    if fs::read(path).map(|old| old == data).unwrap_or(false) {
        return Ok(());
    }
    fs::write(path, data)
}

/// Au lancement (Linux) : raccourci et icône pour que GNOME affiche l'icône de
/// l'application dans le dock, Alt+Tab et la vue des activités. Le raccourci est
/// mis à jour si l'AppImage a été déplacée. Ne change pas le gestionnaire par défaut.
pub fn ensure_desktop_entry() -> io::Result<()> {
    let data = data_home().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, t!("dossier personnel introuvable")))?;
    install_icons(&data)?;
    let apps = data.join("applications");
    fs::create_dir_all(&apps)?;
    let exec = launch_path();
    write_if_changed(&apps.join(DESKTOP_ID), desktop_entry(&exec).as_bytes())?;
    // Anciens noms : raccourci retiré ; s'il était le gestionnaire par défaut, Arbora
    // prend sa place (dossiers et « Afficher dans le dossier »)
    for id in OLD_IDS {
        let old = format!("{id}.desktop");
        if !apps.join(&old).exists() {
            continue;
        }
        let _ = fs::remove_file(apps.join(&old));
        if let Some(config) = config_home() {
            let mimeapps = config.join("mimeapps.list");
            let text = fs::read_to_string(&mimeapps).unwrap_or_default();
            let was_default = parse_ini(&text)
                .get("Default Applications")
                .and_then(|m| m.get("inode/directory"))
                .is_some_and(|v| v.split(';').next() == Some(old.as_str()));
            if was_default {
                fs::write(&mimeapps, set_mime_default(&text, "inode/directory", DESKTOP_ID))?;
            }
        }
    }
    // Service « Afficher dans le dossier » : suit l'AppImage si elle a été déplacée
    let service = data.join("dbus-1/services/org.freedesktop.FileManager1.service");
    if service.exists() {
        write_if_changed(&service, fm1_service(&exec).as_bytes())?;
    }
    Ok(())
}

/// Dock de GNOME : si un ancien raccourci (« rse-fs.desktop », « fichiers.desktop »)
/// y était épinglé, Arbora prend sa place (sinon l'épingle disparaît avec lui)
pub fn migrate_dock_favorite() {
    let Ok(out) = std::process::Command::new("gsettings").args(["get", "org.gnome.shell", "favorite-apps"]).output() else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let list = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let fixed = replace_favorites(&list, OLD_IDS, DESKTOP_ID);
    if fixed != list {
        let _ = std::process::Command::new("gsettings").args(["set", "org.gnome.shell", "favorite-apps", &fixed]).status();
    }
}

/// Liste des favoris du dock (« ['a.desktop', 'b.desktop'] ») où les anciens
/// raccourcis sont remplacés par le nouveau, une seule fois, à la place du premier
fn replace_favorites(list: &str, old_ids: &[&str], new_id: &str) -> String {
    let new = format!("'{new_id}'");
    let olds: Vec<String> = old_ids.iter().map(|id| format!("'{id}.desktop'")).collect();
    if !olds.iter().any(|o| list.contains(o.as_str())) {
        return list.to_string();
    }
    let inner = list.trim().trim_start_matches('[').trim_end_matches(']');
    let mut out: Vec<String> = Vec::new();
    for item in inner.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let item = if olds.iter().any(|o| o == item) { new.clone() } else { item.to_string() };
        if !out.contains(&item) {
            out.push(item);
        }
    }
    format!("[{}]", out.join(", "))
}

fn fm1_service(exec: &Path) -> String {
    format!("[D-BUS Service]\nName=org.freedesktop.FileManager1\nExec=\"{}\" --service\n", exec.display())
}

/// Reprise des données des anciens noms (« RSE-FS », « Fichiers ») : le dossier des
/// préférences (préférences, serveurs, disques SharePoint, associations) et celui
/// des données (favoris, rclone) sont renommés, une fois. Le nom le plus récent
/// l'emporte.
pub fn migrate_old_name() {
    let bases = [dirs::config_dir(), dirs::data_dir(), dirs::home_dir().map(|h| h.join(".local/lib"))];
    for base in bases.into_iter().flatten() {
        let new = base.join(APP_DIR);
        for id in OLD_IDS {
            let old = base.join(id);
            if old.is_dir() && !new.exists() {
                let _ = fs::rename(&old, &new);
            }
        }
    }
}

/// Chemin à lancer : celui de l'AppImage si l'on tourne dans une AppImage.
pub fn launch_path() -> PathBuf {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
        .unwrap_or_else(|| PathBuf::from(APP_ID))
}

/// Icône du raccourci : chemin complet du SVG installé. GNOME l'affiche alors tout de
/// suite ; avec un simple nom (« arbora »), une icône installée pendant la session
/// n'est trouvée qu'après une reconnexion, et le dock montre l'icône générique.
fn icon_ref() -> String {
    data_home()
        .map(|d| d.join("icons/hicolor/scalable/apps").join(format!("{APP_ID}.svg")))
        .filter(|p| p.exists())
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| APP_ID.to_string())
}

fn desktop_entry(exec: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Arbora\nGenericName=Gestionnaire de fichiers\n\
         GenericName[en]=File Manager\nGenericName[de]=Dateiverwaltung\nGenericName[it]=Gestore di file\n\
         Comment=Parcourir, prévisualiser et créer des fichiers\nComment[en]=Browse, preview and create files\n\
         Comment[de]=Dateien durchsuchen, ansehen und erstellen\nComment[it]=Sfoglia, visualizza in anteprima e crea file\n\
         Exec=\"{}\" %U\nIcon={}\nTerminal=false\n\
         Categories=System;FileTools;FileManager;\nKeywords=fichiers;dossiers;aperçu;documents;\n\
         MimeType=inode/directory;\nStartupWMClass={APP_ID}\n",
        exec.display(),
        icon_ref()
    )
}

/// Fait d'Arbora le gestionnaire de dossiers par défaut pour l'utilisateur.
pub fn install_as_default() -> io::Result<()> {
    let data = data_home().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, t!("dossier personnel introuvable")))?;
    let config = config_home().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, t!("dossier de configuration introuvable")))?;
    let exec = launch_path();

    install_icons(&data)?;
    let apps = data.join("applications");
    fs::create_dir_all(&apps)?;
    fs::write(apps.join(DESKTOP_ID), desktop_entry(&exec))?;

    // « Afficher dans le dossier » des navigateurs : service D-Bus activable
    let services = data.join("dbus-1/services");
    fs::create_dir_all(&services)?;
    fs::write(services.join("org.freedesktop.FileManager1.service"), fm1_service(&exec))?;

    fs::create_dir_all(&config)?;
    let mimeapps = config.join("mimeapps.list");
    let old = fs::read_to_string(&mimeapps).unwrap_or_default();
    fs::write(&mimeapps, set_mime_default(&old, "inode/directory", DESKTOP_ID))?;
    Ok(())
}

/// Rend la main au gestionnaire d'origine (Nautilus, Dolphin…).
pub fn restore_default(previous: &str) -> io::Result<()> {
    let data = data_home().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, t!("dossier personnel introuvable")))?;
    let config = config_home().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, t!("dossier de configuration introuvable")))?;
    let _ = fs::remove_file(data.join("dbus-1/services/org.freedesktop.FileManager1.service"));
    let mimeapps = config.join("mimeapps.list");
    let old = fs::read_to_string(&mimeapps).unwrap_or_default();
    fs::write(&mimeapps, set_mime_default(&old, "inode/directory", previous))?;
    Ok(())
}

/// Est-on actuellement le gestionnaire par défaut ?
pub fn is_default() -> bool {
    config_home()
        .and_then(|c| fs::read_to_string(c.join("mimeapps.list")).ok())
        .map(|t| {
            let ini = parse_ini(&t);
            ini.get("Default Applications")
                .and_then(|m| m.get("inode/directory"))
                .map(|v| v.split(';').next() == Some(DESKTOP_ID))
                .unwrap_or(false)
        })
        .unwrap_or(false)
}

/// Gestionnaire d'origine du bureau, utilisé pour revenir en arrière.
pub fn original_manager(d: Desktop) -> &'static str {
    match d {
        Desktop::Kde => "org.kde.dolphin.desktop",
        _ => "org.gnome.Nautilus.desktop",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bureaux() {
        assert_eq!(Desktop::from_env("ubuntu:GNOME"), Desktop::Gnome);
        assert_eq!(Desktop::from_env("KDE:plasma"), Desktop::Kde);
        assert_eq!(Desktop::from_env("XFCE"), Desktop::OtherLinux);
    }

    #[test]
    fn kde() {
        let t = "[General]\nAccentColor=61,174,233\nColorScheme=BreezeDark\nfont=Noto Sans,10,-1,5,50,0\n\n\
                 [Colors:Window]\nBackgroundNormal=32,35,38\nForegroundNormal=252,252,252\n[Icons]\nTheme=breeze-dark\n";
        let k = parse_kdeglobals(t);
        assert_eq!(k.accent, Some((61, 174, 233)));
        assert_eq!(k.window_bg, Some((32, 35, 38)));
        assert_eq!(k.icon_theme.as_deref(), Some("breeze-dark"));
        assert_eq!(k.font.as_deref(), Some("Noto Sans"));
        assert_eq!(k.is_dark(), Some(true));
    }

    #[test]
    fn windows() {
        let out = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\DWM\r\n    AccentColor    REG_DWORD    0xffd77800\r\n\r\n";
        let v = parse_reg_dword(out).unwrap();
        assert_eq!(windows_accent(v), (0x00, 0x78, 0xd7));
        assert_eq!(parse_reg_dword("    AppsUseLightTheme    REG_DWORD    0x0"), Some(0));
    }

    #[test]
    fn uris() {
        assert_eq!(uri_to_path("file:///home/a%20b/%C3%A9t%C3%A9"), Some(PathBuf::from("/home/a b/été")));
        assert_eq!(uri_to_path("file://localhost/tmp"), Some(PathBuf::from("/tmp")));
        assert_eq!(uri_to_path("/tmp/x"), Some(PathBuf::from("/tmp/x")));
        assert_eq!(uri_to_path("https://exemple.ch"), None);
        assert_eq!(uri_to_path("file:///x%2"), Some(PathBuf::from("/x%2")));
    }

    #[test]
    fn mimeapps() {
        let a = set_mime_default("", "inode/directory", "arbora.desktop");
        assert_eq!(a, "[Default Applications]\ninode/directory=arbora.desktop;\n");
        let b = "[Added Associations]\nx=y\n\n[Default Applications]\ntext/plain=gedit.desktop\ninode/directory=org.gnome.Nautilus.desktop;\n[Other]\nz=1\n";
        let r = set_mime_default(b, "inode/directory", "arbora.desktop");
        assert!(r.contains("inode/directory=arbora.desktop;"));
        assert!(!r.contains("Nautilus"));
        assert!(r.contains("text/plain=gedit.desktop"));
        assert!(r.contains("[Other]\nz=1"));
    }

    #[test]
    fn symbolique() {
        let s = recolor_symbolic(r##"<svg><g fill="#2e3436"><path fill="#2E3436"/></g></svg>"##, "#ffffff");
        assert_eq!(s, r##"<svg fill="#ffffff" color="#ffffff"><g fill="#ffffff"><path fill="#ffffff"/></g></svg>"##);
        let t = recolor_symbolic(r##"<svg x="1"><path d="M0"/><path fill="currentColor"/></svg>"##, "#aabbcc");
        assert!(t.starts_with(r##"<svg fill="#aabbcc""##) && !t.contains("currentColor"));
    }

    #[test]
    fn favoris_du_dock() {
        let l = "['org.gnome.Nautilus.desktop', 'rse-fs.desktop', 'firefox.desktop']";
        assert_eq!(replace_favorites(l, OLD_IDS, DESKTOP_ID), "['org.gnome.Nautilus.desktop', 'arbora.desktop', 'firefox.desktop']");
        let l = "['fichiers.desktop', 'arbora.desktop', 'rse-fs.desktop']";
        assert_eq!(replace_favorites(l, OLD_IDS, DESKTOP_ID), "['arbora.desktop']");
        let l = "['firefox.desktop']";
        assert_eq!(replace_favorites(l, OLD_IDS, DESKTOP_ID), l);
        assert_eq!(replace_favorites("@as []", OLD_IDS, DESKTOP_ID), "@as []");
    }

    #[test]
    fn index_icones() {
        let roots = icon_roots();
        let idx = IconIndex::build("Adwaita", &roots);
        if idx.len() == 0 {
            return; // pas de thème installé sur cette machine
        }
        // Thème incomplet (serveurs de GitHub : Adwaita réduit, sans icônes de fichiers) :
        // rien à vérifier
        let Some(folder) = idx.lookup(&["folder"]) else { return };
        assert!(folder.to_string_lossy().ends_with(".svg"), "{:?}", folder);
        assert!(idx.lookup(&["inexistant", "go-previous-symbolic"]).is_some());
        assert!(idx.lookup(&["x-office-document"]).is_some());
    }
}
