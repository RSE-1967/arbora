//! Icônes du système : thème d'icônes freedesktop sous Linux (Adwaita, Breeze, Papirus…),
//! police Segoe Fluent Icons sous Windows, symboles de secours ailleurs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, OnceLock};

use eframe::egui::{self, Color32, FontFamily, FontId, Image, Rect, RichText, Vec2};

use crate::builtin_icons;
use crate::desktop::{self, IconIndex};
use crate::kinds::{extension, FileKind};

pub struct Icons {
    index: Option<Arc<IconIndex>>,
    rx: Option<Receiver<IconIndex>>,
    theme: String,
    glyphs: bool,
    /// Icônes symboliques recolorées : (nom, couleur) -> SVG
    cache: RefCell<HashMap<(String, Color32), Option<Arc<[u8]>>>>,
    /// Textures rendues : (icône, taille en pixels) -> texture
    /// Textures par icône, puis par taille en pixels (consultées sans allocation)
    textures: RefCell<HashMap<String, Vec<(u32, Option<egui::TextureHandle>)>>>,
}

/// SVG avec resvg, PNG avec image ; résultat à `px` pixels sur le plus grand côté
fn rasterize(bytes: &[u8], svg: bool, px: u32) -> Option<egui::ColorImage> {
    if svg {
        let opt = resvg::usvg::Options::default();
        let tree = resvg::usvg::Tree::from_data(bytes, &opt).ok()?;
        let size = tree.size();
        let scale = px as f32 / size.width().max(size.height()).max(1.0);
        let w = (size.width() * scale).round().max(1.0) as u32;
        let h = (size.height() * scale).round().max(1.0) as u32;
        let mut pm = resvg::tiny_skia::Pixmap::new(w, h)?;
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(scale, scale), &mut pm.as_mut());
        Some(egui::ColorImage::from_rgba_premultiplied([w as usize, h as usize], pm.data()))
    } else {
        let img = image::load_from_memory(bytes).ok()?;
        let img = if img.width().max(img.height()) != px {
            img.resize(px, px, image::imageops::FilterType::Lanczos3)
        } else {
            img
        };
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw()))
    }
}

/// Index du thème d'icônes préparé dès le démarrage, pendant que la fenêtre se crée
static PREFETCH: std::sync::Mutex<Option<(String, Receiver<IconIndex>)>> = std::sync::Mutex::new(None);

pub fn prefetch(theme: &str) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let (tx, rx) = mpsc::channel();
    let t = theme.to_string();
    std::thread::spawn(move || {
        let _ = tx.send(IconIndex::build(&t, &desktop::icon_roots()));
    });
    if let Ok(mut g) = PREFETCH.lock() {
        *g = Some((theme.to_string(), rx));
    }
}

impl Icons {
    pub fn new(glyphs: bool) -> Self {
        Icons {
            index: None,
            rx: None,
            theme: String::new(),
            glyphs,
            cache: RefCell::new(HashMap::new()),
            textures: RefCell::new(HashMap::new()),
        }
    }

    /// Construit l'index du thème en arrière-plan (Linux uniquement).
    pub fn load_theme(&mut self, theme: &str, ctx: &egui::Context) {
        if !cfg!(target_os = "linux") || theme == self.theme {
            return;
        }
        self.theme = theme.to_string();
        // Index déjà en préparation depuis le démarrage du programme ?
        let early = PREFETCH.lock().ok().and_then(|mut g| g.take()).filter(|(t, _)| t == theme);
        if let Some((_, rx)) = early {
            self.rx = Some(rx);
            return;
        }
        let (tx, rx) = mpsc::channel();
        let t = theme.to_string();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let idx = IconIndex::build(&t, &desktop::icon_roots());
            let _ = tx.send(idx);
            ctx.request_repaint();
        });
        self.rx = Some(rx);
    }

    pub fn poll(&mut self) {
        if let Some(rx) = &self.rx {
            if let Ok(idx) = rx.try_recv() {
                self.index = Some(Arc::new(idx));
                self.cache.borrow_mut().clear();
                self.textures.borrow_mut().clear();
                self.rx = None;
            }
        }
    }

    fn path(&self, names: &[&str]) -> Option<String> {
        self.index
            .as_ref()?
            .lookup(names)
            .map(|p| format!("file://{}", p.display()))
    }

    /// Icône d'une application (nom du thème ou chemin absolu)
    pub fn app_icon(&self, icon: Option<&str>) -> Option<String> {
        let icon = icon?;
        if icon.starts_with('/') {
            return Some(format!("file://{icon}"));
        }
        self.path(&[icon, "application-x-executable"])
    }

    /// Icône en couleur d'un fichier ou d'un dossier.
    pub fn file_uri(&self, path: &Path, kind: FileKind) -> Option<String> {
        if self.index.is_none() {
            return None;
        }
        if path.to_string_lossy().contains("://") {
            return self.path(&["network-server", "network-workgroup", "folder-remote", "folder"]);
        }
        if kind == FileKind::Folder {
            if crate::network::gvfs_root().map(|r| path.parent() == Some(r.as_path())).unwrap_or(false) {
                return self.path(&["folder-remote", "network-server", "folder"]);
            }
            return self.path(&[special_folder(path).unwrap_or("folder"), "folder", "inode-directory"]);
        }
        let ext = extension(path);
        let names: &[&str] = match ext.as_str() {
            "pdf" => &["application-pdf", "x-office-document"],
            "docx" | "doc" => &[
                "application-vnd.openxmlformats-officedocument.wordprocessingml.document",
                "application-msword",
                "x-office-document",
            ],
            "odt" | "rtf" => &["application-vnd.oasis.opendocument.text", "x-office-document"],
            "xlsx" | "xls" => &[
                "application-vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                "application-vnd.ms-excel",
                "x-office-spreadsheet",
            ],
            "ods" => &["application-vnd.oasis.opendocument.spreadsheet", "x-office-spreadsheet"],
            "csv" | "tsv" => &["text-csv", "x-office-spreadsheet"],
            "pptx" | "ppt" => &[
                "application-vnd.openxmlformats-officedocument.presentationml.presentation",
                "x-office-presentation",
            ],
            "odp" => &["application-vnd.oasis.opendocument.presentation", "x-office-presentation"],
            "html" | "htm" => &["text-html", "text-x-generic"],
            "md" | "markdown" => &["text-markdown", "text-x-generic"],
            "json" => &["application-json", "text-x-script", "text-x-generic"],
            "zip" => &["application-zip", "package-x-generic"],
            "svg" => &["image-svg+xml", "image-x-generic"],
            "sh" | "bash" => &["application-x-shellscript", "text-x-script"],
            "py" => &["text-x-python", "text-x-script"],
            "rs" => &["text-rust", "text-x-script"],
            "appimage" => &["application-x-executable", "application-x-generic"],
            _ => match kind {
                FileKind::Image => &["image-x-generic"],
                FileKind::Text => &["text-x-generic"],
                FileKind::Code => &["text-x-script", "text-x-generic"],
                FileKind::Document => &["x-office-document"],
                FileKind::Spreadsheet => &["x-office-spreadsheet"],
                FileKind::Presentation => &["x-office-presentation"],
                FileKind::Pdf => &["application-pdf"],
                FileKind::Audio => &["audio-x-generic"],
                FileKind::Video => &["video-x-generic"],
                FileKind::Archive => &["package-x-generic", "application-x-archive"],
                _ => &["application-x-generic", "text-x-generic"],
            },
        };
        self.path(names)
    }

    /// Texture d'une icône rendue exactement à `px` pixels de l'écran.
    /// Une version est gardée par taille : sur un écran 2×, le dossier de la grille
    /// (64 points) est dessiné sur 128 pixels, celui de la liste sur 40, etc.
    fn raster(
        &self,
        ctx: &egui::Context,
        key: &str,
        px: u32,
        svg: bool,
        data: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Option<egui::TextureHandle> {
        if let Some(sizes) = self.textures.borrow().get(key) {
            if let Some((_, t)) = sizes.iter().find(|(p, _)| *p == px) {
                return t.clone();
            }
        }
        let tex = data()
            .and_then(|bytes| rasterize(&bytes, svg, px))
            .map(|img| ctx.load_texture(format!("{key}@{px}"), img, egui::TextureOptions::LINEAR));
        self.textures.borrow_mut().entry(key.to_string()).or_default().push((px, tex.clone()));
        tex
    }

    /// Dessine une icône en couleur (fichier du thème) dans `rect`, nette en HiDPI.
    pub fn paint_uri(&self, ui: &egui::Ui, uri: &str, rect: Rect, tint: Color32) -> bool {
        let ppp = ui.ctx().pixels_per_point();
        let px = (rect.width().max(rect.height()) * ppp).round().clamp(8.0, 1024.0) as u32;
        let path = uri.strip_prefix("file://").unwrap_or(uri);
        let svg = path.ends_with(".svg");
        let Some(tex) = self.raster(ui.ctx(), path, px, svg, || std::fs::read(path).ok()) else {
            return false;
        };
        // Garde les proportions de l'icône
        let s = tex.size_vec2();
        let k = (rect.width() / s.x).min(rect.height() / s.y);
        let r = Rect::from_center_size(rect.center(), s * k);
        Image::new(egui::load::SizedTexture::new(tex.id(), r.size())).tint(tint).paint_at(ui, r);
        true
    }

    /// Icône d'un fichier ou dossier : celle du thème (`uri`) si elle existe, sinon
    /// l'icône intégrée (dossier jaune, page avec pastille de type)
    pub fn paint_entry(&self, ui: &egui::Ui, area: Rect, path: &Path, kind: FileKind, uri: Option<&str>, tint: Color32) {
        if let Some(u) = uri {
            if self.paint_uri(ui, u, area, tint) {
                return;
            }
        }
        let folder = kind == FileKind::Folder;
        let (key, bytes) = if folder {
            ("integree/dossier", builtin_icons::FOLDER_SVG)
        } else {
            ("integree/page", builtin_icons::PAGE_SVG)
        };
        let ppp = ui.ctx().pixels_per_point();
        let px = (area.width().max(area.height()) * ppp).round().clamp(8.0, 1024.0) as u32;
        if let Some(tex) = self.raster(ui.ctx(), key, px, true, || Some(bytes.to_vec())) {
            Image::new(egui::load::SizedTexture::new(tex.id(), area.size())).tint(tint).paint_at(ui, area);
        }
        if !folder {
            builtin_icons::paint_badge(ui, area, kind, &extension(path), tint);
        }
    }

    /// Icône symbolique (monochrome) recolorée, comme le fait GTK, prête à `size` points.
    pub fn symbolic(&self, ctx: &egui::Context, name: &str, color: Color32, size: f32) -> Option<Image<'static>> {
        let px = (size * ctx.pixels_per_point()).round().clamp(8.0, 256.0) as u32;
        // Clé courte et stable ; la texture déjà prête est retrouvée sans relire le SVG
        let key = format!("symbolique/{}/{:08x}", name, u32::from_le_bytes(color.to_array()));
        let cached = self
            .textures
            .borrow()
            .get(key.as_str())
            .and_then(|v| v.iter().find(|(p, _)| *p == px).map(|(_, t)| t.clone()));
        if let Some(tex) = cached {
            let tex = tex?;
            return Some(Image::new(egui::load::SizedTexture::new(tex.id(), Vec2::splat(size))));
        }
        let svg = {
            let mut cache = self.cache.borrow_mut();
            cache
                .entry((name.to_string(), color))
                .or_insert_with(|| {
                    // Thème d'icônes d'abord, puis les quelques icônes intégrées
                    // (vue en colonnes : absente de beaucoup de thèmes et de Windows)
                    let svg = self
                        .index
                        .as_ref()
                        .and_then(|i| i.lookup(&[name]))
                        .and_then(|p| std::fs::read_to_string(p).ok())
                        .or_else(|| crate::builtin_icons::symbolic(name).map(str::to_string))?;
                    let hex = format!("#{:02x}{:02x}{:02x}", color.r(), color.g(), color.b());
                    Some(Arc::from(desktop::recolor_symbolic(&svg, &hex).into_bytes()))
                })
                .clone()
        }?;
        let tex = self.raster(ctx, &key, px, true, || Some(svg.to_vec()))?;
        Some(Image::new(egui::load::SizedTexture::new(tex.id(), Vec2::splat(size))))
    }

    /// Caractère de la police d'icônes de Windows correspondant au nom freedesktop.
    pub fn glyph(&self, name: &str) -> Option<&'static str> {
        if !self.glyphs {
            return None;
        }
        Some(match name {
            "go-previous-symbolic" => "\u{E72B}",
            "go-next-symbolic" => "\u{E72A}",
            "go-up-symbolic" => "\u{E74A}",
            "view-grid-symbolic" => "\u{F0E2}",
            "view-list-symbolic" => "\u{E8FD}",
            "list-add-symbolic" => "\u{E710}",
            "open-menu-symbolic" => "\u{E712}",
            "system-search-symbolic" => "\u{E721}",
            "view-refresh-symbolic" => "\u{E72C}",
            "user-home-symbolic" => "\u{E80F}",
            "user-desktop-symbolic" => "\u{E7F4}",
            "folder-documents-symbolic" => "\u{E8A5}",
            "folder-download-symbolic" => "\u{E896}",
            "folder-pictures-symbolic" => "\u{E91B}",
            "folder-music-symbolic" => "\u{E8D6}",
            "folder-videos-symbolic" => "\u{E714}",
            "user-trash-symbolic" => "\u{E74D}",
            "drive-harddisk-symbolic" => "\u{EDA2}",
            "folder-symbolic" => "\u{E8B7}",
            // Coffres Cryptomator : cadenas fermé et ouvert
            "changes-prevent-symbolic" => "\u{E72E}",
            "changes-allow-symbolic" => "\u{E785}",
            // Panneau de détails de l'Explorateur
            "sidebar-show-right-symbolic" => "\u{E90D}",
            "tab-new-symbolic" => "\u{E710}",
            "pan-down-symbolic" => "\u{E70D}",
            "view-more-symbolic" => "\u{E712}",
            "starred-symbolic" => "\u{E734}",
            "document-open-recent-symbolic" => "\u{E81C}",
            "edit-find-symbolic" => "\u{E721}",
            "edit-copy-symbolic" => "\u{E8C8}",
            "edit-cut-symbolic" => "\u{E8C6}",
            "network-workgroup-symbolic" => "\u{E968}",
            "folder-remote-symbolic" => "\u{E8CE}",
            "drive-removable-media-symbolic" => "\u{E88E}",
            "window-close-symbolic" => "\u{E8BB}",
            "window-minimize-symbolic" => "\u{E921}",
            "window-maximize-symbolic" => "\u{E922}",
            "window-restore-symbolic" => "\u{E923}",
            _ => return None,
        })
    }

    /// Dessine une petite icône d'interface : symbolique, glyphe Windows ou symbole de secours.
    pub fn paint_symbolic(&self, ui: &egui::Ui, rect: Rect, name: &str, fallback: &str, color: Color32) {
        if let Some(img) = self.symbolic(ui.ctx(), name, color, rect.height()) {
            img.paint_at(ui, rect);
        } else if let Some(g) = self.glyph(name) {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                g,
                FontId::new(rect.height(), FontFamily::Name("icones".into())),
                color,
            );
        } else {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                fallback,
                FontId::proportional(rect.height()),
                color,
            );
        }
    }

    /// Bouton de barre d'outils avec icône.
    pub fn button(
        &self,
        ui: &mut egui::Ui,
        name: &str,
        fallback: &str,
        enabled: bool,
        selected: bool,
    ) -> egui::Response {
        let color = if selected { ui.visuals().selection.stroke.color } else { ui.visuals().text_color() };
        let b = if let Some(img) = self.symbolic(ui.ctx(), name, color, 16.0) {
            egui::Button::image(img)
        } else if let Some(g) = self.glyph(name) {
            egui::Button::new(RichText::new(g).family(FontFamily::Name("icones".into())).size(15.0))
        } else {
            egui::Button::new(fallback)
        };
        ui.add_enabled(enabled, b.selected(selected))
    }

    /// Bouton de menu avec icône (repli sur un menu texte).
    pub fn menu<R>(
        &self,
        ui: &mut egui::Ui,
        name: &str,
        fallback: &str,
        add_contents: impl FnOnce(&mut egui::Ui) -> R,
    ) {
        let color = ui.visuals().text_color();
        if let Some(img) = self.symbolic(ui.ctx(), name, color, 16.0) {
            let _ = ui.menu_image_button(img, add_contents);
        } else if let Some(g) = self.glyph(name) {
            let _ = ui.menu_button(RichText::new(g).family(FontFamily::Name("icones".into())).size(15.0), add_contents);
        } else {
            let _ = ui.menu_button(fallback, add_contents);
        }
    }
}

impl Icons {
    /// Flèche ▾ d'un menu, dessinée au trait dans la couleur du texte : nette et bien
    /// visible quel que soit le thème d'icônes (l'icône « pan-down » est petite et
    /// pâle dans plusieurs thèmes)
    pub fn menu_chevron<R>(&self, ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> egui::Response {
        let r = ui
            .scope(|ui| {
                ui.spacing_mut().button_padding.x = 5.0;
                ui.menu_button("    ", add_contents).response
            })
            .inner;
        let c = r.rect.center();
        let (w, h) = (4.0, 2.2);
        let pts = vec![egui::pos2(c.x - w, c.y - h), egui::pos2(c.x, c.y + h), egui::pos2(c.x + w, c.y - h)];
        ui.painter().add(egui::Shape::line(pts, egui::Stroke::new(1.6_f32, ui.visuals().text_color())));
        r
    }
}

/// Nom d'icône des dossiers personnels particuliers (Documents, Images…).
/// Les dossiers personnels ne sont recherchés qu'une fois (lecture de user-dirs.dirs).
pub fn special_folder(path: &Path) -> Option<&'static str> {
    static DIRS: OnceLock<Vec<(PathBuf, &'static str)>> = OnceLock::new();
    let list = DIRS.get_or_init(|| {
        [
            (dirs::home_dir(), "user-home"),
            (dirs::desktop_dir(), "user-desktop"),
            (dirs::document_dir(), "folder-documents"),
            (dirs::download_dir(), "folder-download"),
            (dirs::picture_dir(), "folder-pictures"),
            (dirs::audio_dir(), "folder-music"),
            (dirs::video_dir(), "folder-videos"),
            (dirs::public_dir(), "folder-publicshare"),
            (dirs::template_dir(), "folder-templates"),
        ]
        .into_iter()
        .filter_map(|(p, n)| p.map(|p| (p, n)))
        .collect()
    });
    list.iter().find(|(p, _)| p == path).map(|(_, n)| *n)
}
