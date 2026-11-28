//! Apparence adaptée au système hôte, dessinée par egui :
//! GNOME (Adwaita), KDE Plasma (Breeze), Windows 11 et macOS.
//! Couleurs, mode sombre, couleur d'accent et polices sont lus sur le système.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use eframe::egui::{self, Color32, Rounding, Stroke};

use crate::desktop::{Desktop, KdeTheme};
use crate::gnome::GnomeSettings;

/// Réglages lus sur le système. `None` = information non disponible.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct SystemPrefs {
    pub dark: Option<bool>,
    pub accent: Option<Color32>,
    pub icon_theme: Option<String>,
    pub kde: Option<KdeTheme>,
    /// Réglages GNOME et Nautilus (gsettings)
    pub gnome: Option<GnomeSettings>,
}

/// Couleurs et formes de l'interface.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Palette {
    pub desktop: Desktop,
    pub dark: bool,
    pub accent: Color32,
    pub window: Color32,
    pub view: Color32,
    pub headerbar: Color32,
    pub sidebar: Color32,
    pub entry: Color32,
    pub text: Color32,
    pub border: Color32,
    /// Rayon des boutons ; fenêtres et menus en dérivent
    pub radius: f32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn c(t: (u8, u8, u8)) -> Color32 {
    rgb(t.0, t.1, t.2)
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

pub fn default_accent(d: Desktop) -> Color32 {
    match d {
        Desktop::Gnome | Desktop::OtherLinux => rgb(0x35, 0x84, 0xe4),
        Desktop::Kde => rgb(0x3d, 0xae, 0xe9),
        Desktop::Windows => rgb(0x00, 0x67, 0xc0),
        Desktop::MacOs => rgb(0x00, 0x7a, 0xff),
    }
}

impl Palette {
    pub fn new(desktop: Desktop, dark: bool, accent: Color32, kde: Option<&KdeTheme>) -> Self {
        let border = if dark { Color32::from_white_alpha(24) } else { Color32::from_black_alpha(22) };
        let base = |window, view, headerbar, sidebar, entry, text, radius| Palette {
            desktop,
            dark,
            accent,
            window,
            view,
            headerbar,
            sidebar,
            entry,
            text,
            border,
            radius,
        };
        match (desktop, dark) {
            // libadwaita 1.6
            (Desktop::Gnome | Desktop::OtherLinux, false) => base(
                rgb(0xfa, 0xfa, 0xfb), rgb(0xff, 0xff, 0xff), rgb(0xff, 0xff, 0xff),
                rgb(0xeb, 0xeb, 0xed), rgb(0xeb, 0xeb, 0xed), rgb(0x1e, 0x1e, 0x24), 6.0,
            ),
            (Desktop::Gnome | Desktop::OtherLinux, true) => base(
                rgb(0x22, 0x22, 0x26), rgb(0x1d, 0x1d, 0x20), rgb(0x2e, 0x2e, 0x32),
                rgb(0x2e, 0x2e, 0x32), rgb(0x38, 0x38, 0x3c), rgb(0xff, 0xff, 0xff), 6.0,
            ),
            // Breeze (Plasma 6), complété par les couleurs de kdeglobals
            (Desktop::Kde, _) => {
                let (w, v, h, t) = if dark {
                    (rgb(0x20, 0x23, 0x26), rgb(0x14, 0x16, 0x18), rgb(0x29, 0x2c, 0x30), rgb(0xfc, 0xfc, 0xfc))
                } else {
                    (rgb(0xef, 0xf0, 0xf1), rgb(0xff, 0xff, 0xff), rgb(0xde, 0xe0, 0xe2), rgb(0x23, 0x26, 0x29))
                };
                let k = kde.filter(|k| k.is_dark().map(|d| d == dark).unwrap_or(true));
                let w = k.and_then(|k| k.window_bg).map(c).unwrap_or(w);
                let v = k.and_then(|k| k.view_bg).map(c).unwrap_or(v);
                let h = k.and_then(|k| k.header_bg).map(c).unwrap_or(h);
                let t = k.and_then(|k| k.window_fg).map(c).unwrap_or(t);
                base(w, v, h, w, v, t, 4.0)
            }
            // Windows 11 (Explorateur)
            (Desktop::Windows, false) => base(
                rgb(0xf3, 0xf3, 0xf3), rgb(0xff, 0xff, 0xff), rgb(0xf9, 0xf9, 0xf9),
                rgb(0xf3, 0xf3, 0xf3), rgb(0xff, 0xff, 0xff), rgb(0x1a, 0x1a, 0x1a), 4.0,
            ),
            (Desktop::Windows, true) => base(
                rgb(0x20, 0x20, 0x20), rgb(0x19, 0x19, 0x19), rgb(0x2b, 0x2b, 0x2b),
                rgb(0x20, 0x20, 0x20), rgb(0x2d, 0x2d, 0x2d), rgb(0xff, 0xff, 0xff), 4.0,
            ),
            // macOS (Finder)
            (Desktop::MacOs, false) => base(
                rgb(0xec, 0xec, 0xec), rgb(0xff, 0xff, 0xff), rgb(0xf6, 0xf6, 0xf6),
                rgb(0xe8, 0xe6, 0xe9), rgb(0xff, 0xff, 0xff), rgb(0x1d, 0x1d, 0x1f), 6.0,
            ),
            (Desktop::MacOs, true) => base(
                rgb(0x2b, 0x2b, 0x2b), rgb(0x1e, 0x1e, 0x1e), rgb(0x38, 0x38, 0x38),
                rgb(0x28, 0x28, 0x28), rgb(0x3a, 0x3a, 0x3a), rgb(0xf5, 0xf5, 0xf7), 6.0,
            ),
        }
    }

    /// Couleur d'accent lisible comme texte sur le fond courant.
    pub fn accent_fg(&self) -> Color32 {
        if self.dark {
            mix(self.accent, Color32::WHITE, 0.35)
        } else {
            mix(self.accent, Color32::BLACK, 0.2)
        }
    }

    /// Arrondi des éléments sélectionnés : 4 pixels sous Windows 11, plus doux ailleurs
    pub fn item_round(&self) -> f32 {
        match self.desktop {
            Desktop::Windows => 4.0,
            Desktop::MacOs => 6.0,
            _ => 8.0,
        }
    }

    /// Fond des éléments sélectionnés dans la liste des fichiers. L'Explorateur de
    /// Windows 11 et Nautilus les teintent de la couleur d'accent ; la barre latérale
    /// reste grise.
    pub fn content_selection_bg(&self) -> Color32 {
        match self.desktop {
            Desktop::Windows => self.accent.gamma_multiply(if self.dark { 0.40 } else { 0.20 }),
            // Nautilus (GNOME 43 et suivants) : fichiers choisis teintés de l'accent
            Desktop::Gnome | Desktop::OtherLinux => self.accent.gamma_multiply(if self.dark { 0.32 } else { 0.18 }),
            _ => self.selection_bg(),
        }
    }

    /// Fond d'une ligne sélectionnée (liste, barre latérale).
    pub fn selection_bg(&self) -> Color32 {
        match self.desktop {
            // Nautilus : sélection grise neutre, comme la barre latérale d'Adwaita
            Desktop::Gnome | Desktop::OtherLinux => self.text.gamma_multiply(if self.dark { 0.12 } else { 0.09 }),
            // Windows et macOS : sélection plus marquée
            Desktop::MacOs => self.accent.gamma_multiply(if self.dark { 0.75 } else { 0.85 }),
            Desktop::Windows => self.text.gamma_multiply(if self.dark { 0.10 } else { 0.07 }),
            _ => self.accent.gamma_multiply(if self.dark { 0.45 } else { 0.22 }),
        }
    }

    pub fn selection_fg(&self) -> Color32 {
        match self.desktop {
            Desktop::MacOs => Color32::WHITE,
            Desktop::Windows | Desktop::Gnome | Desktop::OtherLinux => self.text,
            _ => self.accent_fg(),
        }
    }

    pub fn visuals(&self) -> egui::Visuals {
        let mut v = if self.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        let tint = |a: f32| self.text.gamma_multiply(a);

        v.override_text_color = None;
        v.panel_fill = self.window;
        v.window_fill = if self.dark { self.headerbar } else { self.view };
        v.extreme_bg_color = self.entry;
        v.faint_bg_color = tint(0.04);
        v.code_bg_color = tint(0.08);
        v.hyperlink_color = self.accent_fg();
        v.selection.bg_fill = self.content_selection_bg();
        v.selection.stroke = Stroke::new(1.0_f32, self.selection_fg());
        v.window_rounding = Rounding::same(self.radius * 2.0);
        v.menu_rounding = Rounding::same(self.radius * 1.4);
        v.window_stroke = Stroke::new(1.0_f32, self.border);
        // Ombre large et douce, comme les fenêtres de dialogue de GNOME
        v.window_shadow = egui::epaint::Shadow {
            offset: egui::vec2(0.0, 6.0),
            blur: 28.0,
            spread: 0.0,
            color: Color32::from_black_alpha(if self.dark { 120 } else { 50 }),
        };

        let r = Rounding::same(self.radius);
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.rounding = r;
            w.expansion = 0.0;
            w.fg_stroke = Stroke::new(1.0_f32, self.text);
        }
        v.widgets.noninteractive.bg_fill = self.window;
        v.widgets.noninteractive.weak_bg_fill = self.window;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, self.border);

        // Boutons : plats sous GNOME, avec contour sous KDE, Windows et macOS
        let outlined = !matches!(self.desktop, Desktop::Gnome | Desktop::OtherLinux);
        let btn_stroke = if outlined { Stroke::new(1.0_f32, self.border) } else { Stroke::NONE };
        v.widgets.inactive.weak_bg_fill = if outlined { self.entry } else { tint(0.08) };
        v.widgets.inactive.bg_fill = tint(0.10);
        v.widgets.inactive.bg_stroke = btn_stroke;

        v.widgets.hovered.weak_bg_fill = if outlined { mix(self.entry, self.text, 0.06) } else { tint(0.12) };
        v.widgets.hovered.bg_fill = tint(0.14);
        v.widgets.hovered.bg_stroke = if self.desktop == Desktop::Kde {
            Stroke::new(1.0_f32, self.accent)
        } else {
            btn_stroke
        };

        v.widgets.active.weak_bg_fill = if outlined { mix(self.entry, self.text, 0.12) } else { tint(0.20) };
        v.widgets.active.bg_fill = tint(0.22);
        v.widgets.active.bg_stroke = btn_stroke;

        v.widgets.open.weak_bg_fill = tint(0.12);
        v.widgets.open.bg_fill = tint(0.14);
        v.widgets.open.bg_stroke = btn_stroke;
        v
    }
}

// ---------------------------------------------------------------------------
// Lecture des réglages du système
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn read_system(desktop: Desktop) -> SystemPrefs {
    use zbus::zvariant::OwnedValue;

    let mut prefs = SystemPrefs::default();
    if desktop == Desktop::Kde {
        prefs.kde = KdeTheme::load();
    }

    if let Ok(conn) = zbus::blocking::Connection::session() {
        let read = |ns: &str, key: &str| -> Option<OwnedValue> {
            let reply = conn
                .call_method(
                    Some("org.freedesktop.portal.Desktop"),
                    "/org/freedesktop/portal/desktop",
                    Some("org.freedesktop.portal.Settings"),
                    "ReadOne",
                    &(ns, key),
                )
                .ok()?;
            let body = reply.body();
            let value = body.deserialize::<OwnedValue>().ok();
            value
        };
        if let Some(v) = read("org.freedesktop.appearance", "color-scheme") {
            if let Ok(n) = u32::try_from(v) {
                // 0 = pas de préférence, 1 = sombre, 2 = clair
                prefs.dark = match n {
                    1 => Some(true),
                    2 => Some(false),
                    _ => None,
                };
            }
        }
        if let Some(v) = read("org.freedesktop.appearance", "accent-color") {
            if let Ok((r, g, b)) = <(f64, f64, f64)>::try_from(v) {
                if [r, g, b].iter().all(|x| (0.0..=1.0).contains(x)) {
                    let q = |x: f64| (x * 255.0).round() as u8;
                    prefs.accent = Some(Color32::from_rgb(q(r), q(g), q(b)));
                }
            }
        }
        if desktop != Desktop::Kde {
            if let Some(v) = read("org.gnome.desktop.interface", "icon-theme") {
                if let Ok(s) = String::try_from(v) {
                    prefs.icon_theme = Some(s);
                }
            }
        }
    }

    // GNOME : gsettings complète le portail et donne les préférences de Nautilus
    if desktop != Desktop::Kde {
        if let Some(g) = crate::gnome::read() {
            if prefs.dark.is_none() {
                prefs.dark = g.dark;
            }
            if prefs.accent.is_none() {
                prefs.accent = g.accent.map(c);
            }
            if prefs.icon_theme.is_none() {
                prefs.icon_theme = g.icon_theme.clone();
            }
            prefs.gnome = Some(g);
        }
    }

    if let Some(k) = &prefs.kde {
        if prefs.dark.is_none() {
            prefs.dark = k.is_dark();
        }
        if prefs.accent.is_none() {
            prefs.accent = k.accent.or(k.selection_bg).map(c);
        }
        let dark = prefs.dark.unwrap_or(false);
        prefs.icon_theme = Some(
            k.icon_theme
                .clone()
                .unwrap_or_else(|| if dark { "breeze-dark".into() } else { "breeze".into() }),
        );
    }
    prefs
}

#[cfg(target_os = "windows")]
fn read_system(_desktop: Desktop) -> SystemPrefs {
    let (dark, accent) = crate::desktop::windows_prefs();
    SystemPrefs { dark, accent: accent.map(c), ..Default::default() }
}

#[cfg(target_os = "macos")]
fn read_system(_desktop: Desktop) -> SystemPrefs {
    let (dark, accent) = crate::desktop::mac_prefs();
    SystemPrefs { dark, accent: accent.map(c), ..Default::default() }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
fn read_system(_desktop: Desktop) -> SystemPrefs {
    SystemPrefs::default()
}

/// Première lecture des réglages, lancée dès le démarrage du programme, pendant que
/// la fenêtre se crée : la première image a déjà les bonnes couleurs.
static FIRST: std::sync::Mutex<Option<Receiver<SystemPrefs>>> = std::sync::Mutex::new(None);

pub fn prefetch_system(desktop: Desktop) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(read_system(desktop));
    });
    if let Ok(mut g) = FIRST.lock() {
        *g = Some(rx);
    }
}

/// Processus `dconf watch` en cours, arrêté à la fermeture de la fenêtre
static DCONF: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);

pub fn stop_watchers() {
    if let Ok(mut g) = DCONF.lock() {
        if let Some(mut c) = g.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Signal à chaque changement d'un réglage GNOME utile (thème, polices, Nautilus…).
/// `dconf watch` est prévenu instantanément par GNOME : pas besoin d'interroger.
#[cfg(target_os = "linux")]
fn change_signal() -> Option<Receiver<()>> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let mut child = Command::new("dconf").args(["watch", "/"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let out = child.stdout.take()?;
    if let Ok(mut g) = DCONF.lock() {
        *g = Some(child);
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        const KEYS: [&str; 3] = ["/org/gnome/desktop/", "/org/gtk/", "/org/gnome/nautilus/"];
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if KEYS.iter().any(|k| line.starts_with(k)) && tx.send(()).is_err() {
                break;
            }
        }
    });
    Some(rx)
}

#[cfg(not(target_os = "linux"))]
fn change_signal() -> Option<Receiver<()>> {
    None
}

/// Lit les réglages dans un fil séparé et suit leurs changements pendant que
/// l'application tourne. Sous GNOME, la mise à jour est immédiate (dconf) ; ailleurs,
/// les réglages sont relus toutes les 3 secondes.
pub fn spawn_watcher(ctx: egui::Context, desktop: Desktop) -> Receiver<SystemPrefs> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut last: Option<SystemPrefs> = None;
        let first = FIRST.lock().ok().and_then(|mut g| g.take()).and_then(|r| r.recv().ok());
        let mut next = first;
        let mut signal = if matches!(desktop, Desktop::Gnome | Desktop::OtherLinux) { change_signal() } else { None };
        loop {
            let p = next.take().unwrap_or_else(|| read_system(desktop));
            if last.as_ref() != Some(&p) {
                if tx.send(p.clone()).is_err() {
                    break;
                }
                ctx.request_repaint();
                last = Some(p);
            }
            let lost = match &signal {
                Some(rx) => match rx.recv_timeout(Duration::from_secs(30)) {
                    Ok(()) => {
                        // Un changement de thème touche plusieurs clés : on les regroupe
                        std::thread::sleep(Duration::from_millis(60));
                        while rx.try_recv().is_ok() {}
                        false
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => false,
                    // dconf s'est arrêté : retour à la lecture périodique
                    Err(mpsc::RecvTimeoutError::Disconnected) => true,
                },
                None => {
                    std::thread::sleep(Duration::from_secs(3));
                    false
                }
            };
            if lost {
                signal = None;
            }
        }
    });
    rx
}

// ---------------------------------------------------------------------------
// Polices du système
// ---------------------------------------------------------------------------

fn font_candidates(name: &str) -> Vec<String> {
    let compact: String = name.chars().filter(|c| !c.is_whitespace()).collect();
    ["-Regular.ttf", "-Regular.otf", "-VF.otf", "-VF.ttf", ".ttf", ".otf", "[wght].ttf", "[wdth,wght].ttf", "-R.ttf"]
        .iter()
        .map(|suffix| format!("{compact}{suffix}"))
        .collect()
}

fn ui_fonts(desktop: Desktop, preferred: Option<&str>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    if let Some(p) = preferred {
        v.extend(font_candidates(p));
    }
    if desktop == Desktop::Kde {
        // Police choisie dans les réglages de Plasma, par ex. « Noto Sans »
        if let Some(name) = KdeTheme::load().and_then(|k| k.font) {
            let compact: String = name.chars().filter(|c| !c.is_whitespace()).collect();
            v.push(format!("{compact}-Regular.ttf"));
            v.push(format!("{compact}-Regular.otf"));
            v.push(format!("{compact}.ttf"));
        }
    }
    let base: &[&str] = match desktop {
        Desktop::Windows => &["SegUIVar.ttf", "segoeui.ttf", "arial.ttf"],
        Desktop::MacOs => &["SFNS.ttf", "SFNSText.ttf", "Helvetica.ttc"],
        Desktop::Kde => &["NotoSans-Regular.ttf", "NotoSans[wdth,wght].ttf", "DejaVuSans.ttf"],
        _ => &[
            "AdwaitaSans-Regular.ttf",
            "Cantarell-Regular.otf",
            "Cantarell-VF.otf",
            "Ubuntu-R.ttf",
            "Ubuntu[wdth,wght].ttf",
            "NotoSans-Regular.ttf",
            "DejaVuSans.ttf",
        ],
    };
    v.extend(base.iter().map(|s| s.to_string()));
    v
}

const MONO_FONTS: &[&str] = &[
    "AdwaitaMono-Regular.ttf",
    "SourceCodePro-Regular.otf",
    "HackNerdFont-Regular.ttf",
    "Hack-Regular.ttf",
    "UbuntuMono-R.ttf",
    "NotoSansMono-Regular.ttf",
    "DejaVuSansMono.ttf",
    "CascadiaMono.ttf",
    "consola.ttf",
    "SFNSMono.ttf",
    "Menlo.ttc",
];

/// Police d'icônes de Windows 11 / Windows 10
const GLYPH_FONTS: &[&str] = &["SegoeIcons.ttf", "segmdl2.ttf"];

fn font_dirs() -> Vec<PathBuf> {
    let mut v = vec![
        PathBuf::from("/usr/share/fonts"),
        PathBuf::from("/usr/local/share/fonts"),
        PathBuf::from("/run/host/fonts"),
        PathBuf::from("C:\\Windows\\Fonts"),
        PathBuf::from("/System/Library/Fonts"),
        PathBuf::from("/Library/Fonts"),
    ];
    if let Some(d) = dirs::data_dir() {
        v.push(d.join("fonts"));
    }
    if let Some(h) = dirs::home_dir() {
        v.push(h.join(".fonts"));
        v.push(h.join("Library/Fonts"));
        v.push(h.join("AppData/Local/Microsoft/Windows/Fonts"));
    }
    // Polices livrées avec l'AppImage (usr/bin/../share/fonts)
    if let Some(bin) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        v.insert(0, bin.join("../share/fonts"));
    }
    v
}

fn collect(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth > 4 || out.len() > 30_000 {
        return;
    }
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            // Le type vient de la lecture du dossier : pas d'appel système par fichier
            let is_dir = match e.file_type() {
                Ok(t) if t.is_symlink() => p.is_dir(),
                Ok(t) => t.is_dir(),
                Err(_) => false,
            };
            if is_dir {
                collect(&p, depth + 1, out);
            } else {
                out.push(p);
            }
        }
    }
}

/// Index des polices installées : nom de fichier en minuscules vers chemin.
/// Construit une seule fois ; le premier dossier de `font_dirs` est prioritaire.
fn font_index() -> &'static std::collections::HashMap<String, PathBuf> {
    static IDX: std::sync::OnceLock<std::collections::HashMap<String, PathBuf>> = std::sync::OnceLock::new();
    IDX.get_or_init(|| {
        let mut files = Vec::new();
        for d in font_dirs() {
            collect(&d, 0, &mut files);
        }
        files
            .into_iter()
            .rev()
            .filter_map(|p| Some((p.file_name()?.to_string_lossy().to_lowercase(), p)))
            .collect()
    })
}

/// Lance la recherche des polices dès le démarrage, pendant que la fenêtre se crée
pub fn prefetch_fonts() {
    std::thread::spawn(|| {
        font_index();
    });
}

fn find_font<S: AsRef<str>>(names: &[S]) -> Option<Vec<u8>> {
    let idx = font_index();
    names
        .iter()
        .filter_map(|n| idx.get(&n.as_ref().to_lowercase()))
        .find_map(|p| std::fs::read(p).ok())
}

/// Installe les polices du système en tête de liste ; celles d'egui restent en secours
/// (elles fournissent les symboles). Renvoie vrai si la police d'icônes Windows est chargée.
pub fn install_system_fonts(ctx: &egui::Context, desktop: Desktop, preferred: Option<&str>) -> bool {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(bytes) = find_font(&ui_fonts(desktop, preferred)[..]) {
        fonts.font_data.insert("systeme".into(), egui::FontData::from_owned(bytes));
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "systeme".into());
    }
    if let Some(bytes) = find_font(MONO_FONTS) {
        fonts.font_data.insert("systeme_mono".into(), egui::FontData::from_owned(bytes));
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .insert(0, "systeme_mono".into());
    }

    let proportional = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();

    // Police d'icônes (Windows). La famille existe toujours pour éviter toute erreur.
    let mut glyphs = false;
    let mut icon_list = Vec::new();
    if desktop == Desktop::Windows {
        if let Some(bytes) = find_font(GLYPH_FONTS) {
            fonts.font_data.insert("icones".into(), egui::FontData::from_owned(bytes));
            icon_list.push("icones".to_string());
            glyphs = true;
        }
    }
    icon_list.extend(proportional.iter().cloned());
    fonts.families.insert(egui::FontFamily::Name("icones".into()), icon_list);

    // Polices des documents Word et Excel.
    // Carlito et Caladea ont les mêmes dimensions que Calibri et Cambria.
    for (family, candidates) in [
        ("doc", DOC_SANS),
        ("doc_b", DOC_SANS_BOLD),
        ("doc_serif", DOC_SERIF),
        ("doc_serif_b", DOC_SERIF_BOLD),
    ] {
        let mut list = Vec::new();
        if let Some(bytes) = find_font(candidates) {
            let key = format!("police_{family}");
            fonts.font_data.insert(key.clone(), egui::FontData::from_owned(bytes));
            list.push(key);
        }
        list.extend(proportional.iter().cloned());
        fonts.families.insert(egui::FontFamily::Name(family.into()), list);
    }
    ctx.set_fonts(fonts);
    glyphs
}

const DOC_SANS: &[&str] = &[
    "Carlito-Regular.ttf",
    "calibri.ttf",
    "LiberationSans-Regular.ttf",
    "Arimo-Regular.ttf",
    "arial.ttf",
    "NotoSans-Regular.ttf",
    "DejaVuSans.ttf",
];
const DOC_SANS_BOLD: &[&str] = &[
    "Carlito-Bold.ttf",
    "calibrib.ttf",
    "LiberationSans-Bold.ttf",
    "Arimo-Bold.ttf",
    "arialbd.ttf",
    "NotoSans-Bold.ttf",
    "DejaVuSans-Bold.ttf",
    "Cantarell-Bold.otf",
    "Ubuntu-B.ttf",
];
const DOC_SERIF: &[&str] = &[
    "Caladea-Regular.ttf",
    "cambria.ttc",
    "LiberationSerif-Regular.ttf",
    "Tinos-Regular.ttf",
    "times.ttf",
    "NotoSerif-Regular.ttf",
    "DejaVuSerif.ttf",
];
const DOC_SERIF_BOLD: &[&str] = &[
    "Caladea-Bold.ttf",
    "cambriab.ttf",
    "LiberationSerif-Bold.ttf",
    "Tinos-Bold.ttf",
    "timesbd.ttf",
    "NotoSerif-Bold.ttf",
    "DejaVuSerif-Bold.ttf",
];
