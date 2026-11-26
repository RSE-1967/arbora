//! Miniatures de la vue grille. Ordre de recherche :
//! 1. cache commun ~/.cache/thumbnails (créé par Nautilus ou par nous) ;
//! 2. création en arrière-plan pour les PDF (hayro) et les images, puis
//!    enregistrement dans le cache commun pour les prochaines fois.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use eframe::egui;

use crate::kinds::{extension, FileKind};
use crate::thumbcache;

pub enum Thumb {
    /// Fichier PNG du cache, chargé par egui
    Uri(String),
    Texture(egui::TextureHandle),
}

enum Slot {
    Pending,
    Ready(Thumb),
    Missing,
}

struct Job {
    /// Dossier pour lequel la miniature a été demandée (voir `Thumbs::gen`)
    gen: u64,
    path: PathBuf,
    mtime: u64,
    kind: FileKind,
}

enum Result_ {
    Cache(PathBuf),
    Pixels([usize; 2], Vec<u8>),
    Nothing,
}

pub struct Thumbs {
    slots: HashMap<PathBuf, Slot>,
    tx: Sender<Job>,
    rx: Receiver<(PathBuf, Result_)>,
    /// Augmenté à chaque changement de dossier : les demandes de l'ancien dossier
    /// encore en file sont abandonnées
    gen: Arc<std::sync::atomic::AtomicU64>,
    pub enabled: bool,
}

const SIZE: u32 = 256;

impl Thumbs {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, jobs) = mpsc::channel::<Job>();
        let (done_tx, rx) = mpsc::channel();
        // Plusieurs fils de travail se partagent la file : un par cœur du processeur,
        // entre 2 et 6, en laissant un cœur libre pour l'interface
        let workers = std::thread::available_parallelism().map(|n| n.get().saturating_sub(1).clamp(2, 6)).unwrap_or(2);
        // File partagée, traitée de la plus récente à la plus ancienne : en défilant
        // vite, les vignettes visibles passent avant celles déjà dépassées
        let jobs = Arc::new(std::sync::Mutex::new((jobs, Vec::<Job>::new())));
        let gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        for _ in 0..workers {
            let jobs = jobs.clone();
            let done_tx = done_tx.clone();
            let ctx = ctx.clone();
            let gen = gen.clone();
            std::thread::spawn(move || loop {
                let job = {
                    let Ok(mut g) = jobs.lock() else { break };
                    let (rx, stack) = &mut *g;
                    while let Ok(j) = rx.try_recv() {
                        stack.push(j);
                    }
                    match stack.pop() {
                        Some(j) => Some(j),
                        None => rx.recv().ok(),
                    }
                };
                let Some(job) = job else { break };
                if job.gen != gen.load(std::sync::atomic::Ordering::Relaxed) {
                    continue;
                }
                let r = make(&job);
                if done_tx.send((job.path, r)).is_err() {
                    break;
                }
                ctx.request_repaint();
            });
        }
        Thumbs { slots: HashMap::new(), tx, rx, gen, enabled: true }
    }

    /// Vide la mémoire (changement de dossier ou actualisation)
    pub fn clear(&mut self) {
        self.slots.clear();
        self.gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        // Au plus 12 nouvelles textures par image : pas d'à-coup pendant le défilement
        for _ in 0..12 {
            let Ok((path, r)) = self.rx.try_recv() else { return };
            let slot = match r {
                Result_::Cache(p) => Slot::Ready(Thumb::Uri(format!("file://{}", p.display()))),
                Result_::Pixels(size, rgba) => {
                    let img = egui::ColorImage::from_rgba_unmultiplied(size, &rgba);
                    let tex = ctx.load_texture(path.display().to_string(), img, egui::TextureOptions::LINEAR);
                    Slot::Ready(Thumb::Texture(tex))
                }
                Result_::Nothing => Slot::Missing,
            };
            self.slots.insert(path, slot);
        }
        // Il en reste peut-être : la suite à l'image suivante
        ctx.request_repaint();
    }

    /// Miniature disponible, ou None (demande lancée si besoin).
    pub fn get(&mut self, path: &Path, mtime: u64, kind: FileKind) -> Option<&Thumb> {
        if !self.enabled || !matches!(kind, FileKind::Image | FileKind::Pdf | FileKind::Video | FileKind::Document | FileKind::Spreadsheet | FileKind::Presentation) {
            return None;
        }
        if !self.slots.contains_key(path) {
            self.slots.insert(path.to_path_buf(), Slot::Pending);
            let gen = self.gen.load(std::sync::atomic::Ordering::Relaxed);
            let _ = self.tx.send(Job { gen, path: path.to_path_buf(), mtime, kind });
            return None;
        }
        match self.slots.get(path) {
            Some(Slot::Ready(t)) => Some(t),
            _ => None,
        }
    }
}

fn encode_png(w: u32, h: u32, rgba: Vec<u8>) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(w, h, rgba)?;
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .ok()?;
    Some(buf)
}

fn make(job: &Job) -> Result_ {
    // Le PNG du cache est décodé ici, hors de l'interface, pour qu'elle reste fluide
    if let Some(p) = thumbcache::lookup(&job.path, job.mtime) {
        return match image::open(&p) {
            Ok(img) => {
                let t = img.to_rgba8();
                let (w, h) = t.dimensions();
                Result_::Pixels([w as usize, h as usize], t.into_raw())
            }
            Err(_) => Result_::Cache(p),
        };
    }
    let pixels = match job.kind {
        FileKind::Pdf => pdf_first_page(&job.path),
        FileKind::Image if extension(&job.path) != "svg" => image_thumb(&job.path),
        FileKind::Document | FileKind::Spreadsheet | FileKind::Presentation => office_thumb(&job.path),
        _ => None,
    };
    match pixels {
        Some((w, h, rgba)) => {
            // Partagé avec Nautilus et les autres applications
            if let Some(png) = encode_png(w as u32, h as u32, rgba.clone()) {
                let _ = thumbcache::store(&job.path, job.mtime, &png, "large");
            }
            Result_::Pixels([w, h], rgba)
        }
        None => Result_::Nothing,
    }
}

fn to_rgba(img: image::DynamicImage, max: u32) -> (usize, usize, Vec<u8>) {
    let t = img.thumbnail(max, max).to_rgba8();
    let (w, h) = t.dimensions();
    (w as usize, h as usize, t.into_raw())
}

/// Documents bureautiques : aperçu enregistré dans le fichier par LibreOffice ou Office,
/// sinon dessin de la première page (Word) ou du début de la feuille (Excel).
fn office_thumb(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    use std::io::Read;
    let ext = extension(path);
    if let Ok(f) = std::fs::File::open(path) {
        if let Ok(mut a) = zip::ZipArchive::new(f) {
            for name in [
                "Thumbnails/thumbnail.png",
                "docProps/thumbnail.jpeg",
                "docProps/thumbnail.jpg",
                "docProps/thumbnail.png",
            ] {
                let mut buf = Vec::new();
                let ok = match a.by_name(name) {
                    Ok(mut z) => z.read_to_end(&mut buf).is_ok(),
                    Err(_) => false,
                };
                if ok {
                    if let Ok(img) = image::load_from_memory(&buf) {
                        return Some(to_rgba(img, SIZE));
                    }
                }
            }
        }
    }
    match ext.as_str() {
        "doc" | "dot" => {
            let d = crate::office::load_doc(path).ok()?;
            let c = crate::docthumb::render_doc(&d.model, SIZE, &|_: &str| None);
            Some((c.w as usize, c.h as usize, c.rgba))
        }
        "xls" | "xlt" => {
            let sheet = crate::office::load_xls(path, 0).ok()?;
            let c = crate::docthumb::render_sheet(&sheet, SIZE, SIZE * 181 / 256);
            Some((c.w as usize, c.h as usize, c.rgba))
        }
        "docx" | "docm" => {
            let d = crate::office::load_docx(path).ok()?;
            let imgs = |rid: &str| -> Option<(u32, u32, Vec<u8>)> {
                let (_, bytes) = d.images.get(rid)?;
                let (w, h, rgba) = to_rgba(image::load_from_memory(bytes).ok()?, 400);
                Some((w as u32, h as u32, rgba))
            };
            let c = crate::docthumb::render_doc(&d.model, SIZE, &imgs);
            Some((c.w as usize, c.h as usize, c.rgba))
        }
        // Fichiers LibreOffice sans miniature intégrée (rare : créés par d'autres outils)
        "odt" | "odp" => {
            let d = crate::office::load_odf_doc(path, ext == "odp").ok()?;
            let imgs = |rid: &str| -> Option<(u32, u32, Vec<u8>)> {
                let (_, bytes) = d.images.get(rid)?;
                let (w, h, rgba) = to_rgba(image::load_from_memory(bytes).ok()?, 400);
                Some((w as u32, h as u32, rgba))
            };
            let c = crate::docthumb::render_doc(&d.model, SIZE, &imgs);
            Some((c.w as usize, c.h as usize, c.rgba))
        }
        "ods" => {
            let sheet = crate::office::load_ods(path, 0).ok()?;
            let c = crate::docthumb::render_sheet(&sheet, SIZE, SIZE * 181 / 256);
            Some((c.w as usize, c.h as usize, c.rgba))
        }
        "xlsx" | "xlsm" => {
            let sheet = crate::office::load_xlsx(path, 0).ok()?;
            let c = crate::docthumb::render_sheet(&sheet, SIZE, SIZE * 181 / 256);
            Some((c.w as usize, c.h as usize, c.rgba))
        }
        _ => None,
    }
}

fn image_thumb(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let len = std::fs::metadata(path).ok()?.len();
    if len > 60_000_000 {
        return None;
    }
    let img = image::open(path).ok()?.thumbnail(SIZE, SIZE).to_rgba8();
    let (w, h) = img.dimensions();
    Some((w as usize, h as usize, img.into_raw()))
}

fn pdf_first_page(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    use hayro::hayro_syntax::Pdf;
    let data = std::fs::read(path).ok()?;
    let pdf = Pdf::new(Arc::new(data)).ok()?;
    let pages = pdf.pages();
    let page = pages.get(0)?;
    let mb = page.media_box();
    let w = (mb.x1 - mb.x0).abs() as f32;
    let h = (mb.y1 - mb.y0).abs() as f32;
    let scale = if w > 1.0 && h > 1.0 { (SIZE as f32 / w.max(h)).min(2.0) } else { 0.3 };
    let settings = hayro::RenderSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        ..Default::default()
    };
    let interp = hayro::hayro_interpret::InterpreterSettings::default();
    let pixmap = hayro::render(page, &interp, &settings);
    let (pw, ph) = (pixmap.width() as usize, pixmap.height() as usize);
    let rgba = pixmap.data_as_u8_slice().to_vec();
    if rgba.len() != pw * ph * 4 || pw == 0 || ph == 0 {
        return None;
    }
    Some((pw, ph, rgba))
}
