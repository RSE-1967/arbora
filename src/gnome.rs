//! Réglages de GNOME et de Nautilus, lus avec `gsettings` (sans dépendance).
//! Arbora suit ainsi les mêmes préférences que le gestionnaire de fichiers d'origine.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub type Rgb = (u8, u8, u8);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WinButton {
    Minimize,
    Maximize,
    Close,
}

/// Boutons de fenêtre à gauche et à droite, réglage « button-layout ».
#[derive(Clone, PartialEq, Debug)]
pub struct ButtonLayout {
    pub left: Vec<WinButton>,
    pub right: Vec<WinButton>,
}

impl Default for ButtonLayout {
    fn default() -> Self {
        // Valeur de GNOME : « appmenu:close »
        ButtonLayout { left: Vec::new(), right: vec![WinButton::Close] }
    }
}

pub fn parse_button_layout(s: &str) -> ButtonLayout {
    let conv = |part: &str| -> Vec<WinButton> {
        part.split(',')
            .filter_map(|b| match b.trim() {
                "minimize" => Some(WinButton::Minimize),
                "maximize" => Some(WinButton::Maximize),
                "close" => Some(WinButton::Close),
                _ => None,
            })
            .collect()
    };
    match s.split_once(':') {
        Some((l, r)) => ButtonLayout { left: conv(l), right: conv(r) },
        None => ButtonLayout { left: Vec::new(), right: conv(s) },
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThumbPolicy {
    Never,
    LocalOnly,
    Always,
}

#[derive(Clone, PartialEq, Debug)]
pub struct GnomeSettings {
    /// Some(true) sombre, Some(false) clair, None sans préférence
    pub dark: Option<bool>,
    pub accent: Option<Rgb>,
    pub icon_theme: Option<String>,
    /// (famille, taille en points)
    pub font: Option<(String, f32)>,
    pub mono_font: Option<(String, f32)>,
    pub text_scale: f32,
    pub clock_24h: bool,
    pub buttons: ButtonLayout,
    pub show_hidden: bool,
    pub dirs_first: bool,
    pub grid_view: bool,
    /// "name", "size", "type", "mtime", "atime", "starred"
    pub sort: String,
    pub sort_reverse: bool,
    pub single_click: bool,
    pub detailed_dates: bool,
    pub thumbnails: ThumbPolicy,
    pub grid_zoom: String,
    pub list_zoom: String,
    pub item_counts: bool,
    pub remember_recent: bool,
    pub delete_permanently: bool,
    /// Délai maximal entre les deux clics d'un double clic, en millisecondes
    pub double_click_ms: u32,
}

impl Default for GnomeSettings {
    fn default() -> Self {
        GnomeSettings {
            dark: None,
            accent: None,
            icon_theme: None,
            font: None,
            mono_font: None,
            text_scale: 1.0,
            clock_24h: true,
            buttons: ButtonLayout::default(),
            show_hidden: false,
            dirs_first: true,
            grid_view: true,
            sort: "name".into(),
            sort_reverse: false,
            single_click: false,
            detailed_dates: false,
            thumbnails: ThumbPolicy::LocalOnly,
            grid_zoom: "medium".into(),
            list_zoom: "small".into(),
            item_counts: true,
            remember_recent: true,
            delete_permanently: false,
            double_click_ms: 400,
        }
    }
}

/// Couleurs d'accent de GNOME 47 et suivants
pub fn accent_by_name(name: &str) -> Option<Rgb> {
    Some(match name {
        "blue" => (0x35, 0x84, 0xe4),
        "teal" => (0x21, 0x90, 0xa4),
        "green" => (0x3a, 0x94, 0x4a),
        "yellow" => (0xc8, 0x88, 0x00),
        "orange" => (0xed, 0x5b, 0x00),
        "red" => (0xe6, 0x2d, 0x42),
        "pink" => (0xd5, 0x61, 0x99),
        "purple" => (0x91, 0x41, 0xac),
        "slate" => (0x6f, 0x83, 0x96),
        _ => return None,
    })
}

/// Valeur GVariant texte -> chaîne simple : 'abc' -> abc, uint32 3 -> 3
fn unquote(v: &str) -> String {
    let v = v.trim();
    let v = v.strip_prefix("uint32 ").or_else(|| v.strip_prefix("int32 ")).unwrap_or(v);
    if v.len() >= 2 && ((v.starts_with('\'') && v.ends_with('\'')) || (v.starts_with('"') && v.ends_with('"'))) {
        v[1..v.len() - 1].replace("\\'", "'").replace("\\\\", "\\")
    } else {
        v.to_string()
    }
}

/// « Adwaita Sans 11 » -> (« Adwaita Sans », 11)
pub fn parse_font(s: &str) -> Option<(String, f32)> {
    let s = s.trim();
    let (name, size) = s.rsplit_once(' ')?;
    let size: f32 = size.parse().ok()?;
    // Retire les styles éventuels (« Cantarell Bold 11 »)
    let mut words: Vec<&str> = name.split(' ').collect();
    while let Some(last) = words.last() {
        if ["Bold", "Italic", "Regular", "Medium", "Light", "Semi-Bold", "Oblique"].contains(last) {
            words.pop();
        } else {
            break;
        }
    }
    Some((words.join(" "), size))
}

/// Lignes « schéma clé valeur » produites par `gsettings list-recursively`.
pub fn parse_gsettings(text: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for line in text.lines() {
        let mut it = line.splitn(3, ' ');
        if let (Some(schema), Some(key), Some(value)) = (it.next(), it.next(), it.next()) {
            m.insert(format!("{schema} {key}"), unquote(value));
        }
    }
    m
}

impl GnomeSettings {
    pub fn from_map(m: &HashMap<String, String>) -> Self {
        let mut s = GnomeSettings::default();
        let get = |k: &str| m.get(k).map(|v| v.as_str());
        let flag = |k: &str, d: bool| get(k).map(|v| v == "true").unwrap_or(d);

        s.dark = match get("org.gnome.desktop.interface color-scheme") {
            Some("prefer-dark") => Some(true),
            Some("prefer-light") => Some(false),
            _ => None,
        };
        s.accent = get("org.gnome.desktop.interface accent-color").and_then(accent_by_name);
        s.icon_theme = get("org.gnome.desktop.interface icon-theme").map(String::from).filter(|v| !v.is_empty());
        s.font = get("org.gnome.desktop.interface font-name").and_then(parse_font);
        s.mono_font = get("org.gnome.desktop.interface monospace-font-name").and_then(parse_font);
        s.text_scale = get("org.gnome.desktop.interface text-scaling-factor")
            .and_then(|v| v.parse::<f32>().ok())
            .filter(|v| (0.5..=3.0).contains(v))
            .unwrap_or(1.0);
        s.clock_24h = get("org.gnome.desktop.interface clock-format") != Some("12h");
        if let Some(b) = get("org.gnome.desktop.wm.preferences button-layout") {
            s.buttons = parse_button_layout(b);
        }
        s.show_hidden = flag("org.gtk.gtk4.Settings.FileChooser show-hidden", false);
        s.dirs_first = flag("org.gtk.gtk4.Settings.FileChooser sort-directories-first", true);
        s.grid_view = get("org.gnome.nautilus.preferences default-folder-viewer") != Some("list-view");
        if let Some(v) = get("org.gnome.nautilus.preferences default-sort-order") {
            s.sort = v.to_string();
        }
        s.sort_reverse = flag("org.gnome.nautilus.preferences default-sort-in-reverse-order", false);
        s.single_click = get("org.gnome.nautilus.preferences click-policy") == Some("single");
        // « 400 » ou « int32 400 » selon la version de gsettings
        if let Some(ms) = get("org.gnome.desktop.peripherals.mouse double-click")
            .and_then(|v| v.split_whitespace().last())
            .and_then(|v| v.parse::<u32>().ok())
        {
            s.double_click_ms = ms;
        }
        s.detailed_dates = get("org.gnome.nautilus.preferences date-time-format") == Some("detailed");
        s.thumbnails = match get("org.gnome.nautilus.preferences show-image-thumbnails") {
            Some("never") => ThumbPolicy::Never,
            Some("always") => ThumbPolicy::Always,
            _ => ThumbPolicy::LocalOnly,
        };
        s.item_counts = get("org.gnome.nautilus.preferences show-directory-item-counts") != Some("never");
        s.delete_permanently = flag("org.gnome.nautilus.preferences show-delete-permanently", false);
        if let Some(v) = get("org.gnome.nautilus.icon-view default-zoom-level") {
            s.grid_zoom = v.to_string();
        }
        if let Some(v) = get("org.gnome.nautilus.list-view default-zoom-level") {
            s.list_zoom = v.to_string();
        }
        s.remember_recent = flag("org.gnome.desktop.privacy remember-recent-files", true);
        s
    }

    /// Taille des icônes en vue grille (pixels logiques), comme Nautilus 47.
    pub fn grid_icon_size(&self) -> f32 {
        match self.grid_zoom.as_str() {
            "small" => 48.0,
            "large" => 96.0,
            "extra-large" | "largest" | "larger" => 128.0,
            _ => 64.0,
        }
    }

    pub fn list_icon_size(&self) -> f32 {
        match self.list_zoom.as_str() {
            "medium" => 32.0,
            "large" => 48.0,
            "extra-large" | "larger" | "largest" => 64.0,
            _ => 20.0,
        }
    }
}

pub const SCHEMAS: &[&str] = &[
    "org.gnome.desktop.interface",
    "org.gnome.desktop.wm.preferences",
    "org.gnome.desktop.peripherals.mouse",
    "org.gtk.gtk4.Settings.FileChooser",
    "org.gnome.nautilus.preferences",
    "org.gnome.nautilus.icon-view",
    "org.gnome.nautilus.list-view",
    "org.gnome.desktop.privacy",
];

/// Lit tous les réglages utiles. None si gsettings est absent (pas sous GNOME).
pub fn read() -> Option<GnomeSettings> {
    let mut text = String::new();
    let mut ok = false;
    for schema in SCHEMAS {
        if let Ok(out) = std::process::Command::new("gsettings").args(["list-recursively", schema]).output() {
            if out.status.success() {
                ok = true;
                text.push_str(&String::from_utf8_lossy(&out.stdout));
            }
        }
    }
    if !ok {
        return None;
    }
    Some(GnomeSettings::from_map(&parse_gsettings(&text)))
}

/// Écrit un réglage, pour rester synchronisé avec Nautilus (fichiers cachés, tri).
pub fn write(schema: &str, key: &str, value: &str) {
    let _ = std::process::Command::new("gsettings").args(["set", schema, key, value]).status();
}

// ---------------------------------------------------------------------------
// Signets GTK et fichiers récents
// ---------------------------------------------------------------------------

fn decode_uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let b = rest.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h = (b[i + 1] as char).to_digit(16);
            let l = (b[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (h, l) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).into_owned()))
}

/// ~/.config/gtk-3.0/bookmarks : « file:///chemin Nom affiché »
pub fn parse_bookmarks(text: &str) -> Vec<(PathBuf, String)> {
    let mut v = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let (uri, label) = match line.split_once(' ') {
            Some((u, l)) => (u, Some(l.trim().to_string())),
            None => (line, None),
        };
        if let Some(p) = decode_uri_path(uri) {
            let label = label
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            v.push((p, label));
        }
    }
    v
}

/// Modifie le fichier des signets GTK : `label` à `None` retire le signet de `path`,
/// `Some(nom)` le renomme (un nom vide rend le nom du dossier). Les autres lignes
/// restent intactes. Renvoie le nouveau contenu du fichier.
pub fn edit_bookmark(text: &str, path: &Path, label: Option<&str>) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for line in text.lines() {
        let trimmed = line.trim();
        let uri = trimmed.split_once(' ').map(|(u, _)| u).unwrap_or(trimmed);
        if !trimmed.is_empty() && decode_uri_path(uri).as_deref() == Some(path) {
            match label.map(str::trim) {
                None => continue,
                Some("") => out.push_str(uri),
                Some(l) => {
                    out.push_str(uri);
                    out.push(' ');
                    out.push_str(l);
                }
            }
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

/// ~/.local/share/recently-used.xbel : fichiers récents, du plus récent au plus ancien.
pub fn parse_recent(xml: &str) -> Vec<PathBuf> {
    let mut items: Vec<(String, PathBuf)> = Vec::new();
    for chunk in xml.split("<bookmark ").skip(1) {
        let head = chunk.split('>').next().unwrap_or("");
        let attr = |name: &str| -> Option<String> {
            let key = format!("{name}=\"");
            let i = head.find(&key)? + key.len();
            let j = head[i..].find('"')?;
            Some(head[i..i + j].replace("&amp;", "&"))
        };
        let Some(href) = attr("href") else { continue };
        let Some(path) = decode_uri_path(&href) else { continue };
        let date = attr("visited").or_else(|| attr("modified")).unwrap_or_default();
        items.retain(|(_, p)| p != &path);
        items.push((date, path));
    }
    // Les dates ISO 8601 se trient comme du texte
    items.sort_by(|a, b| b.0.cmp(&a.0));
    items.into_iter().map(|(_, p)| p).collect()
}

// ---------------------------------------------------------------------------
// Dates à la manière de Nautilus
// ---------------------------------------------------------------------------

/// (année, mois, jour, heure, minute)
pub type Stamp = (i32, u32, u32, u32, u32);

/// Format « simple » de Nautilus : 17:34, Hier, 3 nov., 3 nov. 2024 (dans la langue
/// de l'interface). Format « détaillé » : 03.11.2026 17:34.
pub fn nautilus_date(file: Stamp, today: (i32, u32, u32), yesterday: (i32, u32, u32), clock_24h: bool, detailed: bool) -> String {
    let (y, mo, d, h, mi) = file;
    let time = if clock_24h {
        format!("{:02}:{:02}", h, mi)
    } else {
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{}:{:02} {}", h12, mi, if h < 12 { "AM" } else { "PM" })
    };
    if detailed {
        return if crate::i18n::current() == crate::i18n::Lang::En {
            format!("{}-{:02}-{:02} {}", y, mo, d, time)
        } else {
            format!("{:02}.{:02}.{} {}", d, mo, y, time)
        };
    }
    if (y, mo, d) == today {
        time
    } else if (y, mo, d) == yesterday {
        t!("Hier").to_string()
    } else if y == today.0 {
        crate::i18n::day_month(d, mo, None)
    } else {
        crate::i18n::day_month(d, mo, Some(y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signets_retirer_renommer() {
        let t = "file:///home/a/Documents\nfile:///home/a/k-SEJ Cours\nfile:///home/a/Mes%20projets Projets\n";
        let r = edit_bookmark(t, Path::new("/home/a/k-SEJ"), None);
        assert_eq!(r, "file:///home/a/Documents\nfile:///home/a/Mes%20projets Projets\n");
        let r = edit_bookmark(t, Path::new("/home/a/Mes projets"), Some("Travail"));
        assert!(r.ends_with("file:///home/a/Mes%20projets Travail\n"));
        let r = edit_bookmark(t, Path::new("/home/a/k-SEJ"), Some(" "));
        assert!(r.contains("\nfile:///home/a/k-SEJ\n"));
        assert_eq!(parse_bookmarks(&r)[1].1, "k-SEJ");
    }

    const SAMPLE: &str = "org.gnome.desktop.interface accent-color 'teal'
org.gnome.desktop.interface color-scheme 'prefer-dark'
org.gnome.desktop.interface font-name 'Adwaita Sans 11'
org.gnome.desktop.interface monospace-font-name 'Adwaita Mono 11'
org.gnome.desktop.interface text-scaling-factor 1.25
org.gnome.desktop.interface clock-format '12h'
org.gnome.desktop.interface icon-theme 'Papirus-Dark'
org.gnome.desktop.wm.preferences button-layout 'appmenu:minimize,maximize,close'
org.gtk.gtk4.Settings.FileChooser show-hidden true
org.gtk.gtk4.Settings.FileChooser sort-directories-first false
org.gnome.nautilus.preferences default-folder-viewer 'list-view'
org.gnome.nautilus.preferences default-sort-order 'mtime'
org.gnome.nautilus.preferences click-policy 'single'
org.gnome.nautilus.icon-view default-zoom-level 'large'
org.gnome.desktop.privacy remember-recent-files false
org.gnome.desktop.interface scaling-factor uint32 0
";

    #[test]
    fn reglages() {
        let s = GnomeSettings::from_map(&parse_gsettings(SAMPLE));
        assert_eq!(s.dark, Some(true));
        assert_eq!(s.accent, Some((0x21, 0x90, 0xa4)));
        assert_eq!(s.font, Some(("Adwaita Sans".to_string(), 11.0)));
        assert_eq!(s.text_scale, 1.25);
        assert!(!s.clock_24h);
        assert_eq!(s.icon_theme.as_deref(), Some("Papirus-Dark"));
        assert_eq!(s.buttons.right, vec![WinButton::Minimize, WinButton::Maximize, WinButton::Close]);
        assert!(s.buttons.left.is_empty());
        assert!(s.show_hidden && !s.dirs_first && !s.grid_view && s.single_click);
        assert_eq!(s.sort, "mtime");
        assert_eq!(s.grid_icon_size(), 96.0);
        assert!(!s.remember_recent);
        let d = GnomeSettings::from_map(&HashMap::new());
        assert!(d.grid_view && d.dirs_first && d.clock_24h);
    }

    #[test]
    fn boutons() {
        let b = parse_button_layout("close,minimize:appmenu");
        assert_eq!(b.left, vec![WinButton::Close, WinButton::Minimize]);
        assert!(b.right.is_empty());
        assert_eq!(parse_font("Cantarell Bold 10.5"), Some(("Cantarell".into(), 10.5)));
    }

    #[test]
    fn signets() {
        let b = parse_bookmarks("file:///home/u/k-SEJ k-SEJ\nfile:///home/u/Mes%20cours\nsftp://serveur/x Srv\n\n");
        assert_eq!(b.len(), 2);
        assert_eq!(b[0], (PathBuf::from("/home/u/k-SEJ"), "k-SEJ".to_string()));
        assert_eq!(b[1], (PathBuf::from("/home/u/Mes cours"), "Mes cours".to_string()));
    }

    #[test]
    fn recents() {
        let x = r#"<xbel><bookmark href="file:///a.pdf" added="2026-01-01T10:00:00Z" modified="2026-01-01T10:00:00Z" visited="2026-01-02T10:00:00Z"><info/></bookmark>
<bookmark href="file:///b%20c.docx" modified="2026-03-01T10:00:00Z"></bookmark>
<bookmark href="https://x.ch" modified="2026-04-01T10:00:00Z"></bookmark></xbel>"#;
        let r = parse_recent(x);
        assert_eq!(r, vec![PathBuf::from("/b c.docx"), PathBuf::from("/a.pdf")]);
    }

    #[test]
    fn dates() {
        let t = (2026, 11, 22);
        let y = (2026, 11, 21);
        assert_eq!(nautilus_date((2026, 11, 22, 9, 5), t, y, true, false), "09:05");
        assert_eq!(nautilus_date((2026, 11, 22, 21, 5), t, y, false, false), "9:05 PM");
        assert_eq!(nautilus_date((2026, 11, 21, 9, 5), t, y, true, false), "Hier");
        assert_eq!(nautilus_date((2026, 8, 3, 9, 5), t, y, true, false), "3 août");
        assert_eq!(nautilus_date((2024, 2, 3, 9, 5), t, y, true, false), "3 févr. 2024");
        assert_eq!(nautilus_date((2024, 2, 3, 9, 5), t, y, true, true), "03.02.2024 09:05");
    }

    #[test]
    fn double_clic() {
        let m = parse_gsettings("org.gnome.desktop.peripherals.mouse double-click 550\n");
        assert_eq!(GnomeSettings::from_map(&m).double_click_ms, 550);
        let m = parse_gsettings("org.gnome.desktop.peripherals.mouse double-click int32 300\n");
        assert_eq!(GnomeSettings::from_map(&m).double_click_ms, 300);
        assert_eq!(GnomeSettings::default().double_click_ms, 400);
    }

    #[test]
    fn vrai_gsettings() {
        // Sur une machine avec gsettings, la lecture complète doit fonctionner
        if let Some(s) = read() {
            assert!(s.text_scale > 0.0);
        }
    }
}
