//! Aperçu des fichiers : images, textes, code, documents Office/OpenDocument,
//! tableaux (CSV, XLSX, ODS) et contenu des dossiers.

use std::error::Error;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use eframe::egui::{self, pos2, vec2, Rect, RichText};

use crate::fs_ops;
use crate::office;
use crate::office_parse::SheetModel;
use crate::kinds::{extension, FileKind};

const TEXT_LIMIT: usize = 200_000;
const MAX_ROWS: usize = 200;
const MAX_COLS: usize = 30;

type Res<T> = Result<T, Box<dyn Error>>;

pub enum Content {
    Image { uri: String },
    Text { text: String, truncated: bool, code: bool },
    /// Markdown mis en forme, avec son texte brut (bouton « Source »)
    Markdown { blocks: Vec<crate::markdown::Block>, text: String, truncated: bool },
    Document { text: String },
    Table { rows: Vec<Vec<String>>, truncated: bool },
    Folder { dirs: usize, files: usize, sample: Vec<(bool, String)> },
    /// Page PDF rendue en pixels RGBA. `key` identifie fichier + page.
    Pdf { key: String, rgba: Arc<Vec<u8>>, size: [usize; 2], page: usize, pages: usize },
    /// Document Word avec sa mise en forme
    Docx(office::RichDoc),
    /// Feuille Excel avec styles, largeurs et fusions
    Sheet(SheetModel),
    Message(String),
}

pub struct Preview {
    pub path: PathBuf,
    pub name: String,
    pub kind: FileKind,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub permissions: Option<String>,
    pub extra: Vec<(String, String)>,
    pub content: Content,
}

impl Preview {
    /// (page ou feuille affichée, nombre total) pour les PDF et classeurs
    pub fn sub_pages(&self) -> Option<(usize, usize)> {
        match &self.content {
            Content::Pdf { page, pages, .. } => Some((*page, *pages)),
            Content::Sheet(s) => Some((s.current, s.names.len())),
            _ => None,
        }
    }
}

pub fn build(path: &Path) -> Preview {
    build_page(path, 0, 1100)
}

/// Largeur d'affichage voulue pour un PDF, en pixels de l'écran, mémorisée par `show`
pub const PDF_PX_ID: &str = "pdf_px_voulu";

/// Hauteur laissée à l'aperçu dans le panneau latéral, fixée par l'application à
/// chaque image d'après la hauteur du panneau (les informations prennent le reste)
const PANEL_H_ID: &str = "apercu_hauteur_panneau";

pub fn set_panel_height(ctx: &egui::Context, h: f32) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(PANEL_H_ID), h));
}

/// Hauteur de l'aperçu dans le panneau (340 points si elle n'a pas été fixée)
pub fn panel_height(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp::<f32>(egui::Id::new(PANEL_H_ID))).unwrap_or(340.0)
}

/// Filtrage des images réduites à l'affichage. Sans mipmaps, une photo de 4000 px
/// montrée sur 500 ne lit qu'un pixel sur huit : image granuleuse et floue à la fois.
const SMOOTH: egui::TextureOptions =
    egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };

/// Comme `build`, en choisissant la page affichée (PDF, feuille Excel) et la largeur
/// en pixels du rendu PDF : la page est dessinée à la taille exacte de l'écran.
pub fn build_page(path: &Path, pdf_page: usize, pdf_px: u32) -> Preview {
    let meta = fs::metadata(path).ok();
    let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
    let kind = FileKind::from_path(path, is_dir);
    let mut extra = Vec::new();

    let content = if is_dir {
        folder(path, &mut extra)
    } else {
        let result = match (kind, extension(path).as_str()) {
            (_, "docx") => match office::load_docx(path) {
                Ok(d) => {
                    extra.push((t!("Mots").into(), d.model.word_count().to_string()));
                    Ok(Content::Docx(d))
                }
                Err(_) => docx(path).map(|t| doc_content(t, &mut extra)),
            },
            (_, ext @ ("odt" | "ott" | "odp" | "otp")) => match office::load_odf_doc(path, ext.ends_with('p')) {
                Ok(d) if !d.model.blocks.is_empty() => {
                    let label = if ext.ends_with('p') { t!("Diapositives") } else { t!("Mots") };
                    let n = if ext.ends_with('p') {
                        1 + d.model.blocks.iter().filter(|b| matches!(b, crate::office_parse::Block::PageBreak)).count()
                    } else {
                        d.model.word_count()
                    };
                    extra.push((label.into(), n.to_string()));
                    Ok(Content::Docx(d))
                }
                _ => odf_text(path).map(|t| doc_content(t, &mut extra)),
            },
            (_, "pptx") => pptx(path).map(|t| doc_content(t, &mut extra)),
            // Anciens formats Office 97-2003
            (_, "doc" | "dot") => office::load_doc(path).map(|d| {
                extra.push((t!("Mots").into(), d.model.word_count().to_string()));
                extra.push((t!("Format").into(), "Word 97-2003".into()));
                Content::Docx(d)
            }),
            (_, "xls" | "xlt") => office::load_xls(path, pdf_page).map(|s| {
                extra.push((t!("Feuilles").into(), s.names.len().to_string()));
                extra.push((t!("Feuille affichée").into(), s.names.get(s.current).cloned().unwrap_or_default()));
                extra.push((t!("Format").into(), "Excel 97-2003".into()));
                Content::Sheet(s)
            }),
            (_, "xlsx") | (_, "xlsm") => match office::load_xlsx(path, pdf_page) {
                Ok(s) => {
                    extra.push((t!("Feuilles").into(), s.names.len().to_string()));
                    extra.push((t!("Feuille affichée").into(), s.names.get(s.current).cloned().unwrap_or_default()));
                    Ok(Content::Sheet(s))
                }
                Err(_) => xlsx(path).map(|t| table_content(t, &mut extra)),
            },
            (_, "ods" | "ots") => match office::load_ods(path, pdf_page) {
                Ok(s) if !s.cells.is_empty() || s.names.len() > 1 => {
                    extra.push((t!("Feuilles").into(), s.names.len().to_string()));
                    extra.push((t!("Feuille affichée").into(), s.names.get(s.current).cloned().unwrap_or_default()));
                    Ok(Content::Sheet(s))
                }
                _ => ods(path).map(|t| table_content(t, &mut extra)),
            },
            (_, "csv") | (_, "tsv") => csv(path).map(|t| table_content(t, &mut extra)),
            (_, "md" | "markdown" | "mdown" | "mkd") => markdown(path, &mut extra),
            (FileKind::Image, ext) => Ok(image(path, ext, &mut extra)),
            (FileKind::Text, _) | (FileKind::Code, _) => text(path, kind == FileKind::Code, &mut extra),
            (FileKind::Pdf, _) => pdf(path, pdf_page, pdf_px, &mut extra),
            (FileKind::Audio, _) | (FileKind::Video, _) => Ok(Content::Message(
                t!("Fichier multimédia.\nDouble-cliquez pour le lire avec le lecteur par défaut.").into(),
            )),
            (FileKind::Archive, ext) => archive(path, ext, &mut extra),
            _ => {
                if looks_like_text(path) {
                    text(path, false, &mut extra)
                } else {
                    Ok(Content::Message(t!("Aucun aperçu disponible pour ce type de fichier.").into()))
                }
            }
        };
        result.unwrap_or_else(|e| Content::Message(tf!("Impossible de lire le fichier :\n{}", e)))
    };

    Preview {
        path: path.to_path_buf(),
        name: fs_ops::name_of(path),
        kind,
        is_dir,
        size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
        modified: meta.as_ref().and_then(|m| m.modified().ok()),
        created: meta.as_ref().and_then(|m| m.created().ok()),
        permissions: meta.as_ref().map(perm_string),
        extra,
        content,
    }
}

// ---------------------------------------------------------------------------
// Construction des contenus
// ---------------------------------------------------------------------------

fn folder(path: &Path, extra: &mut Vec<(String, String)>) -> Content {
    let mut dirs = 0;
    let mut files = 0;
    let sample: Vec<(bool, String)>;
    match fs::read_dir(path) {
        Ok(rd) => {
            let mut items: Vec<(bool, String)> = rd
                .filter_map(|e| e.ok())
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| {
                    let d = e.path().is_dir();
                    (d, e.file_name().to_string_lossy().into_owned())
                })
                .collect();
            items.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.to_lowercase().cmp(&b.1.to_lowercase())));
            for (d, _) in &items {
                if *d {
                    dirs += 1
                } else {
                    files += 1
                }
            }
            sample = items.into_iter().take(14).collect();
        }
        Err(e) => return Content::Message(tf!("Accès refusé : {}", e)),
    }
    extra.push((t!("Contenu").into(), tf!("{} dossiers, {} fichiers", dirs, files)));
    Content::Folder { dirs, files, sample }
}

fn image(path: &Path, ext: &str, extra: &mut Vec<(String, String)>) -> Content {
    if ext != "svg" {
        if let Ok((w, h)) = image::image_dimensions(path) {
            extra.push((t!("Dimensions").into(), tf!("{} × {} pixels", w, h)));
        }
    }
    Content::Image { uri: format!("file://{}", path.display()) }
}

fn read_limited(path: &Path, limit: usize) -> Res<(Vec<u8>, bool)> {
    let f = fs::File::open(path)?;
    let mut buf = Vec::new();
    f.take(limit as u64 + 1).read_to_end(&mut buf)?;
    let truncated = buf.len() > limit;
    buf.truncate(limit);
    Ok((buf, truncated))
}

fn looks_like_text(path: &Path) -> bool {
    match read_limited(path, 4096) {
        Ok((buf, _)) => {
            if buf.is_empty() {
                return true;
            }
            if buf.contains(&0) {
                return false;
            }
            match std::str::from_utf8(&buf) {
                Ok(_) => true,
                // Caractère coupé en fin de tampon : on considère que c'est du texte.
                Err(e) => e.error_len().is_none(),
            }
        }
        Err(_) => false,
    }
}

fn text(path: &Path, code: bool, extra: &mut Vec<(String, String)>) -> Res<Content> {
    let (buf, truncated) = read_limited(path, TEXT_LIMIT)?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    let lines = text.lines().count();
    extra.push((t!("Lignes").into(), format!("{}{}", lines, if truncated { "+" } else { "" })));
    if !code {
        extra.push((t!("Mots").into(), text.split_whitespace().count().to_string()));
    }
    Ok(Content::Text { text, truncated, code })
}

/// Markdown : mis en forme, le texte brut reste disponible
fn markdown(path: &Path, extra: &mut Vec<(String, String)>) -> Res<Content> {
    let (buf, truncated) = read_limited(path, TEXT_LIMIT)?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    extra.push((t!("Mots").into(), text.split_whitespace().count().to_string()));
    extra.push((t!("Format").into(), "Markdown".into()));
    Ok(Content::Markdown { blocks: crate::markdown::parse(&text), text, truncated })
}

fn doc_content(text: String, extra: &mut Vec<(String, String)>) -> Content {
    extra.push((t!("Mots").into(), text.split_whitespace().count().to_string()));
    extra.push((t!("Caractères").into(), text.chars().filter(|c| !c.is_whitespace()).count().to_string()));
    if text.trim().is_empty() {
        Content::Message(t!("Document vide.").into())
    } else {
        Content::Document { text }
    }
}

fn table_content(t: (Vec<Vec<String>>, bool), extra: &mut Vec<(String, String)>) -> Content {
    let (rows, truncated) = t;
    let cols = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    extra.push((
        t!("Tableau").into(),
        tf!("{}{} lignes, {} colonnes", rows.len(), if truncated { "+" } else { "" }, cols),
    ));
    if rows.is_empty() {
        Content::Message(t!("Feuille vide.").into())
    } else {
        Content::Table { rows, truncated }
    }
}

fn archive(path: &Path, ext: &str, extra: &mut Vec<(String, String)>) -> Res<Content> {
    if ext != "zip" {
        return Ok(Content::Message(t!("Archive. Double-cliquez pour l'ouvrir.").into()));
    }
    let a = zip::ZipArchive::new(fs::File::open(path)?)?;
    extra.push((t!("Éléments").into(), a.len().to_string()));
    let mut names: Vec<&str> = a.file_names().collect();
    names.sort();
    let mut text = names.iter().take(300).cloned().collect::<Vec<_>>().join("\n");
    if names.len() > 300 {
        text.push_str("\n…");
    }
    Ok(Content::Text { text, truncated: false, code: true })
}

// ---------------------------------------------------------------------------
// PDF (bibliothèque hayro, pur Rust)
// ---------------------------------------------------------------------------

fn pdf(path: &Path, page_idx: usize, px: u32, extra: &mut Vec<(String, String)>) -> Res<Content> {
    use hayro::hayro_syntax::Pdf;

    let data = fs::read(path)?;
    let pdf = Pdf::new(Arc::new(data)).map_err(|e| tf!("PDF illisible ({})", format!("{:?}", e)))?;
    let pages = pdf.pages();
    let count = pages.len();
    if count == 0 {
        return Ok(Content::Message(t!("Ce PDF ne contient aucune page.").into()));
    }
    let idx = page_idx.min(count - 1);
    let page = pages.get(idx).ok_or(t!("page introuvable"))?;

    // Rendu à la largeur exacte affichée, en pixels de l'écran : pas de réduction
    // à l'affichage, donc un texte net à toutes les échelles (100 %, 125 %, 200 %…)
    let mb = page.media_box();
    let w = (mb.x1 - mb.x0).abs() as f32;
    let px = px.clamp(160, 3200) as f32;
    let scale = if w > 1.0 { (px / w).clamp(0.2, 5.0) } else { 1.5 };
    let settings = hayro::RenderSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        ..Default::default()
    };
    let interp = hayro::hayro_interpret::InterpreterSettings::default();
    let pixmap = hayro::render(page, &interp, &settings);
    let size = [pixmap.width() as usize, pixmap.height() as usize];
    let rgba = pixmap.data_as_u8_slice().to_vec();
    if rgba.len() != size[0] * size[1] * 4 {
        return Err(t!("rendu PDF inattendu").into());
    }

    extra.push((t!("Pages").into(), count.to_string()));
    let mtime = fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Ok(Content::Pdf {
        key: format!("pdf:{}:{}:{}:{}", path.display(), idx, mtime, size[0]),
        rgba: Arc::new(rgba),
        size,
        page: idx,
        pages: count,
    })
}

/// Rectangle calé sur la grille des pixels de l'écran (même taille)
fn snap(ctx: &egui::Context, r: Rect) -> Rect {
    let ppp = ctx.pixels_per_point();
    let min = pos2((r.min.x * ppp).round() / ppp, (r.min.y * ppp).round() / ppp);
    Rect::from_min_size(min, r.size())
}

/// Taille d'affichage d'une image de `px` pixels : un pixel de l'image pour un pixel
/// de l'écran au plus (egui compte sinon un pixel par point, et agrandit donc les
/// images de 25 % à 100 % avec la mise à l'échelle de l'écran : image floue),
/// réduite pour tenir dans `max`, arrondie au pixel près.
fn image_size(ctx: &egui::Context, px: egui::Vec2, max: egui::Vec2) -> egui::Vec2 {
    fit_size(px, max, ctx.pixels_per_point())
}

fn fit_size(px: egui::Vec2, max: egui::Vec2, ppp: f32) -> egui::Vec2 {
    let natural = px / ppp;
    let scale = (max.x / natural.x.max(1.0)).min(max.y / natural.y.max(1.0)).min(1.0);
    let w = (natural.x * scale * ppp).round().max(1.0);
    let h = (natural.y * scale * ppp).round().max(1.0);
    vec2(w / ppp, h / ppp)
}

/// Une seule texture PDF est gardée en mémoire : celle de la page affichée.
fn pdf_texture(ctx: &egui::Context, key: &str, rgba: &[u8], size: [usize; 2]) -> egui::TextureHandle {
    let id = egui::Id::new("texture_pdf");
    if let Some((k, t)) = ctx.data_mut(|d| d.get_temp::<(String, egui::TextureHandle)>(id)) {
        if k == key {
            return t;
        }
    }
    let t = ctx.load_texture(
        key,
        egui::ColorImage::from_rgba_unmultiplied(size, rgba),
        SMOOTH,
    );
    ctx.data_mut(|d| d.insert_temp(id, (key.to_string(), t.clone())));
    t
}

// ---------------------------------------------------------------------------
// Lecture des formats bureautiques (ZIP + XML)
// ---------------------------------------------------------------------------

fn zip_entry(a: &mut zip::ZipArchive<fs::File>, name: &str) -> Res<String> {
    let mut s = String::new();
    a.by_name(name)?.read_to_string(&mut s)?;
    Ok(s)
}

fn open_zip(path: &Path) -> Res<zip::ZipArchive<fs::File>> {
    Ok(zip::ZipArchive::new(fs::File::open(path)?)?)
}

/// Texte brut d'un document, pour « Suggérer des étiquettes » : texte, Word, Excel,
/// PowerPoint, LibreOffice, et PDF si l'outil `pdftotext` (Poppler) est installé.
/// `None` pour les autres formats. Limité aux 200 000 premiers caractères.
pub fn plain_text(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let text = match ext.as_str() {
        "txt" | "md" | "csv" | "tsv" | "htm" | "html" | "xml" | "json" | "rtf" | "eml" => {
            let (bytes, _) = read_limited(path, 256 * 1024).ok()?;
            String::from_utf8_lossy(&bytes).into_owned()
        }
        "docx" | "docm" => docx(path).ok()?,
        "odt" | "ods" | "odp" => odf_text(path).ok()?,
        "pptx" => pptx(path).ok()?,
        "xlsx" | "xlsm" => {
            let mut a = open_zip(path).ok()?;
            let xml = zip_entry(&mut a, "xl/sharedStrings.xml").ok()?;
            xml_to_text(&xml, &["</si>"], &[], &[])
        }
        // Les 5 premières pages suffisent à reconnaître un document
        "pdf" => {
            let out = std::process::Command::new("pdftotext")
                .args(["-q", "-l", "5", "-enc", "UTF-8"])
                .arg(path)
                .arg("-")
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            String::from_utf8_lossy(&out.stdout).into_owned()
        }
        _ => return None,
    };
    Some(match text.char_indices().nth(200_000) {
        Some((i, _)) => text[..i].to_string(),
        None => text,
    })
}

fn docx(path: &Path) -> Res<String> {
    let mut a = open_zip(path)?;
    let xml = zip_entry(&mut a, "word/document.xml")?;
    Ok(xml_to_text(&xml, &["</w:p>"], &["<w:tab/>"], &["<w:br/>"]))
}

fn odf_text(path: &Path) -> Res<String> {
    let mut a = open_zip(path)?;
    let xml = zip_entry(&mut a, "content.xml")?;
    Ok(xml_to_text(
        &xml,
        &["</text:p>", "</text:h>"],
        &["<text:tab/>"],
        &["<text:line-break/>"],
    ))
}

fn pptx(path: &Path) -> Res<String> {
    let mut a = open_zip(path)?;
    let mut slides = Vec::new();
    for n in a.file_names() {
        if let Some(num) = n.strip_prefix("ppt/slides/slide").and_then(|r| r.strip_suffix(".xml")) {
            if let Ok(k) = num.parse::<u32>() {
                slides.push((k, n.to_string()));
            }
        }
    }
    slides.sort();
    let mut out = String::new();
    for (k, n) in slides {
        let xml = zip_entry(&mut a, &n)?;
        out.push_str(&tf!("Diapositive {}\n", k));
        out.push_str(xml_to_text(&xml, &["</a:p>"], &[], &["<a:br/>"]).trim());
        out.push_str("\n\n");
    }
    Ok(out)
}

fn xlsx(path: &Path) -> Res<(Vec<Vec<String>>, bool)> {
    let mut a = open_zip(path)?;
    let shared: Vec<String> = match zip_entry(&mut a, "xl/sharedStrings.xml") {
        Ok(s) => s
            .split("<si>")
            .skip(1)
            .map(|si| decode_entities(&strip_tags(si.split("</si>").next().unwrap_or(""))))
            .collect(),
        Err(_) => Vec::new(),
    };
    let names: Vec<String> = a.file_names().map(String::from).collect();
    let sheet = if names.iter().any(|n| n == "xl/worksheets/sheet1.xml") {
        "xl/worksheets/sheet1.xml".to_string()
    } else {
        names
            .iter()
            .find(|n| n.starts_with("xl/worksheets/") && n.ends_with(".xml"))
            .cloned()
            .ok_or(t!("aucune feuille trouvée"))?
    };
    let xml = zip_entry(&mut a, &sheet)?;

    let mut rows = Vec::new();
    let mut truncated = false;
    for row in xml.split("<row").skip(1) {
        if !(row.starts_with(' ') || row.starts_with('>')) {
            continue;
        }
        if rows.len() >= MAX_ROWS {
            truncated = true;
            break;
        }
        let row = row.split("</row>").next().unwrap_or("");
        let mut cells: Vec<String> = Vec::new();
        for cell in row.split("<c ").skip(1) {
            let gt = match cell.find('>') {
                Some(g) => g,
                None => continue,
            };
            let attrs = format!(" {}", &cell[..gt]);
            let self_closing = cell[..gt].ends_with('/');
            let col = attr(&attrs, "r").map(|r| col_index(&r)).unwrap_or(cells.len());
            if col >= MAX_COLS {
                continue;
            }
            let value = if self_closing {
                String::new()
            } else {
                let body = cell[gt + 1..].split("</c>").next().unwrap_or("");
                let t = attr(&attrs, "t").unwrap_or_default();
                let v = between(body, "<v>", "</v>").map(decode_entities);
                match t.as_str() {
                    "s" => v
                        .and_then(|i| i.trim().parse::<usize>().ok())
                        .and_then(|i| shared.get(i).cloned())
                        .unwrap_or_default(),
                    "inlineStr" => decode_entities(&strip_tags(body)),
                    _ => v.map(|s| s.replace('.', ",")).unwrap_or_default(),
                }
            };
            while cells.len() < col {
                cells.push(String::new());
            }
            if cells.len() == col {
                cells.push(value);
            } else {
                cells[col] = value;
            }
        }
        rows.push(cells);
    }
    Ok((rows, truncated))
}

fn ods(path: &Path) -> Res<(Vec<Vec<String>>, bool)> {
    let mut a = open_zip(path)?;
    let xml = zip_entry(&mut a, "content.xml")?;
    // Première feuille uniquement
    let xml = xml.split("</table:table>").next().unwrap_or("");
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut truncated = false;
    for row in xml.split("<table:table-row").skip(1) {
        if !(row.starts_with(' ') || row.starts_with('>')) {
            continue;
        }
        if rows.len() >= MAX_ROWS {
            truncated = true;
            break;
        }
        let row = row.split("</table:table-row>").next().unwrap_or("");
        let mut cells: Vec<String> = Vec::new();
        for cell in row.split("<table:table-cell").skip(1) {
            let gt = match cell.find('>') {
                Some(g) => g,
                None => continue,
            };
            let attrs = format!(" {}", &cell[..gt]);
            let self_closing = cell[..gt].ends_with('/');
            let rep = attr(&attrs, "table:number-columns-repeated")
                .and_then(|r| r.parse::<usize>().ok())
                .unwrap_or(1);
            let value = if self_closing {
                String::new()
            } else {
                let body = cell[gt + 1..].split("</table:table-cell>").next().unwrap_or("");
                xml_to_text(body, &["</text:p>"], &[], &[]).trim().to_string()
            };
            for _ in 0..rep.min(MAX_COLS) {
                if cells.len() >= MAX_COLS {
                    break;
                }
                cells.push(value.clone());
            }
        }
        while cells.last().map(|c| c.is_empty()).unwrap_or(false) {
            cells.pop();
        }
        rows.push(cells);
    }
    while rows.last().map(|r| r.is_empty()).unwrap_or(false) {
        rows.pop();
    }
    Ok((rows, truncated))
}

fn csv(path: &Path) -> Res<(Vec<Vec<String>>, bool)> {
    let (buf, _) = read_limited(path, TEXT_LIMIT)?;
    let text = String::from_utf8_lossy(&buf);
    let first = text.lines().next().unwrap_or("");
    let delim = [';', ',', '\t']
        .into_iter()
        .max_by_key(|d| first.matches(*d).count())
        .unwrap_or(';');
    let mut rows = Vec::new();
    let mut truncated = false;
    for line in text.lines() {
        if rows.len() >= MAX_ROWS {
            truncated = true;
            break;
        }
        let mut cells = split_csv_line(line, delim);
        cells.truncate(MAX_COLS);
        rows.push(cells);
    }
    Ok((rows, truncated))
}

fn split_csv_line(line: &str, d: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cur.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_quotes = true;
        } else if c == d {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

// ---------------------------------------------------------------------------
// Petits outils XML (sans dépendance)
// ---------------------------------------------------------------------------

fn xml_to_text(xml: &str, para_ends: &[&str], tabs: &[&str], breaks: &[&str]) -> String {
    let mut s = xml.to_string();
    for p in para_ends {
        s = s.replace(p, "\n");
    }
    for t in tabs {
        s = s.replace(t, "\t");
    }
    for b in breaks {
        s = s.replace(b, "\n");
    }
    let s = decode_entities(&strip_tags(&s));
    // Réduit les longues suites de lignes vides
    let mut out = String::with_capacity(s.len());
    let mut empty = 0;
    for line in s.lines() {
        if line.trim().is_empty() {
            empty += 1;
            if empty > 1 {
                continue;
            }
        } else {
            empty = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_string()
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(j) = rest.find(';') {
            if j < 12 {
                let ent = &rest[1..j];
                let rep = match ent {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                        u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                    }
                    _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                    _ => None,
                };
                if let Some(c) = rep {
                    out.push(c);
                    rest = &rest[j + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

fn attr(attrs: &str, name: &str) -> Option<String> {
    let key = format!(" {}=\"", name);
    let i = attrs.find(&key)? + key.len();
    let j = attrs[i..].find('"')?;
    Some(attrs[i..i + j].to_string())
}

fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let j = s[i..].find(end)?;
    Some(&s[i..i + j])
}

/// "AB12" -> 27
fn col_index(r: &str) -> usize {
    let mut n = 0usize;
    for c in r.chars().take_while(|c| c.is_ascii_alphabetic()) {
        n = n * 26 + (c.to_ascii_uppercase() as usize - 'A' as usize + 1);
    }
    n.saturating_sub(1)
}

#[cfg(unix)]
fn perm_string(m: &fs::Metadata) -> String {
    use std::os::unix::fs::PermissionsExt;
    let mode = m.permissions().mode();
    let mut s = String::new();
    for (i, c) in ['r', 'w', 'x', 'r', 'w', 'x', 'r', 'w', 'x'].iter().enumerate() {
        let bit = 1u32 << (8 - i);
        s.push(if mode & bit != 0 { *c } else { '-' });
    }
    format!("{} ({:o})", s, mode & 0o777)
}

#[cfg(not(unix))]
fn perm_string(m: &fs::Metadata) -> String {
    if m.permissions().readonly() {
        t!("Lecture seule").into()
    } else {
        t!("Lecture et écriture").into()
    }
}

// ---------------------------------------------------------------------------
// Affichage
// ---------------------------------------------------------------------------

/// Dessine l'aperçu. `large` = fenêtre d'aperçu rapide (touche Espace).
/// Renvoie la page PDF demandée si l'utilisateur a cliqué sur ◀ ou ▶.
/// Grande icône centrée (dossier, type de fichier sans aperçu) : celle du thème, ou
/// l'icône intégrée sous Windows et macOS
fn big_icon(ui: &mut egui::Ui, icons: &crate::icons::Icons, path: &Path, kind: FileKind, large: bool) {
    let s = if large { 96.0 } else { 72.0 };
    let (r, _) = ui.allocate_exact_size(egui::vec2(s, s), egui::Sense::hover());
    let uri = icons.file_uri(path, kind);
    icons.paint_entry(ui, r, path, kind, uri.as_deref(), egui::Color32::WHITE);
}

/// Informations du panneau, en peu de place pour laisser l'aperçu grandir :
/// le nom, une ligne « type · taille · date », et le reste dans « Détails » (replié,
/// retenu). Le survol du nom donne l'emplacement complet.
fn compact_info(ui: &mut egui::Ui, p: &Preview) {
    ui.add_space(6.0);
    let parent = p.path.parent().map(|x| x.display().to_string()).unwrap_or_default();
    ui.add(egui::Label::new(RichText::new(p.name.as_str()).size(14.0).strong()).wrap()).on_hover_text(&parent);
    let mut line = vec![p.kind.label().to_string()];
    if !p.is_dir {
        line.push(fs_ops::human_size(p.size));
    }
    // Première information propre au type (pages, dimensions…), si elle est courte
    if let Some((k, v)) = p.extra.first().filter(|(_, v)| v.chars().count() <= 24) {
        line.push(format!("{k} {v}"));
    }
    line.push(fs_ops::format_time(p.modified));
    ui.add(egui::Label::new(RichText::new(line.join(" · ")).weak().small()).wrap());
    egui::CollapsingHeader::new(RichText::new(t!("Détails")).small())
        .id_salt("pv_details")
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new("pv_info_court").num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
                let mut row = |k: &str, v: String| {
                    ui.label(RichText::new(k).weak().small());
                    ui.add(egui::Label::new(RichText::new(v).small()).wrap());
                    ui.end_row();
                };
                if !p.is_dir {
                    row(t!("Taille"), tf!("{} ({} octets)", fs_ops::human_size(p.size), p.size));
                }
                for (k, v) in &p.extra {
                    row(k.as_str(), v.clone());
                }
                if p.created.is_some() {
                    row(t!("Créé"), fs_ops::format_time(p.created));
                }
                if let Some(perm) = &p.permissions {
                    row(t!("Droits"), perm.clone());
                }
                row(t!("Emplacement"), parent.clone());
            });
        });
}

pub fn show(ui: &mut egui::Ui, icons: &crate::icons::Icons, p: &Preview, large: bool) -> Option<usize> {
    let mut nav = None;
    ui.push_id(("preview", large), |ui| {
        // Aperçu rapide : presque toute la hauteur de la fenêtre, comme Sushi
        // Panneau : toute la hauteur moins une petite place pour les informations
        let max_h = if large { (ui.ctx().screen_rect().height() - 190.0).max(420.0) } else { panel_height(ui.ctx()) };
        let frame = egui::Frame::none()
            .fill(ui.visuals().extreme_bg_color)
            .rounding(8.0)
            .inner_margin(10.0);

        match &p.content {
            Content::Image { uri } => {
                let w = ui.available_width();
                let img = egui::Image::new(uri.as_str()).texture_options(SMOOTH).rounding(6.0);
                match img.load_for_size(ui.ctx(), vec2(w, max_h)).map(|t| t.size()) {
                    Ok(Some(px)) => {
                        let disp = image_size(ui.ctx(), px, vec2(w, max_h));
                        ui.vertical_centered(|ui| {
                            let (rect, _) = ui.allocate_exact_size(disp, egui::Sense::hover());
                            img.paint_at(ui, snap(ui.ctx(), rect));
                        });
                    }
                    Ok(None) => {
                        ui.vertical_centered(|ui| ui.spinner());
                    }
                    Err(e) => {
                        ui.label(RichText::new(e.to_string()).weak());
                    }
                }
            }
            Content::Text { text, truncated, code } => {
                frame.show(ui, |ui| {
                    egui::ScrollArea::both()
                        .max_height(max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let rt = RichText::new(text.as_str()).monospace().size(12.0);
                            if *code {
                                ui.add(egui::Label::new(rt).extend());
                            } else {
                                ui.add(egui::Label::new(rt).wrap());
                            }
                            if *truncated {
                                ui.label(RichText::new(t!("… (aperçu tronqué)")).weak().italics());
                            }
                        });
                });
            }
            Content::Markdown { blocks, text, truncated } => {
                // Mis en forme ou texte brut : choix gardé pendant la séance
                let id = egui::Id::new("md_source");
                let mut source = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
                ui.horizontal(|ui| {
                    if ui.selectable_label(!source, t!("Mis en forme")).clicked() {
                        source = false;
                    }
                    if ui.selectable_label(source, t!("Source")).clicked() {
                        source = true;
                    }
                });
                ui.ctx().data_mut(|d| d.insert_temp(id, source));
                frame.show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(("md", large))
                        .max_height(max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            if source {
                                ui.add(egui::Label::new(RichText::new(text.as_str()).monospace().size(12.0)).wrap());
                            } else {
                                crate::markdown::show(ui, blocks);
                            }
                            if *truncated {
                                ui.label(RichText::new(t!("… (aperçu tronqué)")).weak().italics());
                            }
                        });
                });
            }
            Content::Document { text } => {
                frame.show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(text.as_str()).size(13.0)).wrap());
                        });
                });
            }
            Content::Table { rows, truncated } => {
                frame.show(ui, |ui| {
                    egui::ScrollArea::both()
                        .max_height(max_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            egui::Grid::new("pv_table")
                                .striped(true)
                                .min_col_width(36.0)
                                .spacing([14.0, 4.0])
                                .show(ui, |ui| {
                                    for (i, row) in rows.iter().enumerate() {
                                        for cell in row {
                                            let mut rt = RichText::new(cell.as_str()).size(12.5);
                                            if i == 0 {
                                                rt = rt.strong();
                                            }
                                            ui.label(rt);
                                        }
                                        ui.end_row();
                                    }
                                });
                            if *truncated {
                                ui.label(RichText::new(t!("… (aperçu limité aux premières lignes)")).weak().italics());
                            }
                        });
                });
            }
            Content::Folder { dirs, files, sample } => {
                ui.vertical_centered(|ui| {
                    big_icon(ui, icons, &p.path, FileKind::Folder, large);
                    let summary = if dirs + files == 0 {
                        t!("Dossier vide").to_string()
                    } else {
                        tf!("{} dossiers, {} fichiers", dirs, files)
                    };
                    ui.label(RichText::new(summary).weak());
                });
                if !sample.is_empty() {
                    ui.add_space(6.0);
                    frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let line = ui.text_style_height(&egui::TextStyle::Body);
                        for (is_dir, name) in sample {
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(egui::vec2(line, line), egui::Sense::hover());
                                let child = p.path.join(name);
                                let kind = FileKind::from_path(&child, *is_dir);
                                let uri = icons.file_uri(&child, kind);
                                icons.paint_entry(ui, r, &child, kind, uri.as_deref(), egui::Color32::WHITE);
                                ui.label(name.as_str());
                            });
                        }
                        if dirs + files > sample.len() {
                            ui.label(RichText::new("…").weak());
                        }
                    });
                }
            }
            Content::Pdf { key, rgba, size, page, pages } => {
                let tex = pdf_texture(ui.ctx(), key, rgba, *size);
                // Place disponible, puis largeur en pixels entiers de l'écran
                let ppp = ui.ctx().pixels_per_point();
                let aspect = size[1] as f32 / size[0].max(1) as f32;
                let max = egui::vec2(ui.available_width() - 2.0, if large { max_h + 120.0 } else { max_h });
                let w_pt = max.x.min(max.y / aspect).max(40.0);
                let px = (w_pt * ppp).round();
                let disp = egui::vec2(px / ppp, px / ppp * aspect);
                // L'application relance le rendu si la page n'a pas la bonne taille.
                // Panneau d'aperçu et aperçu rapide peuvent montrer la page en même
                // temps : la plus grande largeur demandée l'emporte, sinon la grande
                // fenêtre agrandirait un rendu fait pour le panneau (image floue)
                ui.ctx().data_mut(|d| {
                    let id = egui::Id::new(PDF_PX_ID);
                    let want = d.get_temp::<u32>(id).map_or(px as u32, |o| o.max(px as u32));
                    d.insert_temp(id, want);
                });
                ui.vertical_centered(|ui| {
                    egui::Frame::none()
                        .stroke(egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color))
                        .show(ui, |ui| {
                            // Pixel pour pixel : une position à cheval sur deux pixels
                            // de l'écran (mise à l'échelle 125 %, 150 %…) rendrait le
                            // texte flou par interpolation
                            let (rect, _) = ui.allocate_exact_size(disp, egui::Sense::hover());
                            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                            ui.painter().image(tex.id(), snap(ui.ctx(), rect), uv, egui::Color32::WHITE);
                        });
                    if *pages > 1 {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let w = 150.0;
                            ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                            if ui.add_enabled(*page > 0, egui::Button::new("◀")).on_hover_text(t!("Page précédente (Page ↑)")).clicked() {
                                nav = Some(page - 1);
                            }
                            ui.label(tf!("Page {} / {}", page + 1, pages));
                            if ui.add_enabled(page + 1 < *pages, egui::Button::new("▶")).on_hover_text(t!("Page suivante (Page ↓)")).clicked() {
                                nav = Some(page + 1);
                            }
                        });
                    }
                });
            }
            Content::Docx(d) => office::show_docx(ui, d, large),
            Content::Sheet(s) => {
                if let Some(n) = office::show_sheet(ui, s, large) {
                    nav = Some(n);
                }
            }
            Content::Message(msg) => {
                ui.vertical_centered(|ui| {
                    ui.add_space(12.0);
                    big_icon(ui, icons, &p.path, p.kind, large);
                    ui.add_space(6.0);
                    ui.label(RichText::new(msg.as_str()).weak());
                    ui.add_space(12.0);
                });
            }
        }

        if !large {
            compact_info(ui, p);
            return;
        }
        ui.add_space(10.0);
        ui.add(egui::Label::new(RichText::new(p.name.as_str()).size(16.0).strong()).wrap());
        ui.label(RichText::new(p.kind.label()).weak());
        ui.add_space(6.0);
        ui.separator();

        egui::Grid::new("pv_info")
            .num_columns(2)
            .spacing([12.0, 5.0])
            .show(ui, |ui| {
                let mut row = |k: &str, v: String| {
                    ui.label(RichText::new(k).weak());
                    ui.add(egui::Label::new(v).wrap());
                    ui.end_row();
                };
                if !p.is_dir {
                    row(t!("Taille"), tf!("{} ({} octets)", fs_ops::human_size(p.size), p.size));
                }
                for (k, v) in &p.extra {
                    row(k.as_str(), v.clone());
                }
                row(t!("Modifié"), fs_ops::format_time(p.modified));
                if p.created.is_some() {
                    row(t!("Créé"), fs_ops::format_time(p.created));
                }
                if let Some(perm) = &p.permissions {
                    row(t!("Droits"), perm.clone());
                }
                let parent = p
                    .path
                    .parent()
                    .map(|x| x.display().to_string())
                    .unwrap_or_default();
                row(t!("Emplacement"), parent);
            });
    });
    nav
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taille_des_images() {
        // Petite image à 150 % : pas agrandie (200 px = 133,3 points)
        let s = fit_size(vec2(200.0, 100.0), vec2(800.0, 600.0), 1.5);
        assert_eq!((s.x * 1.5).round(), 200.0);
        // Grande photo : réduite pour tenir, proportions gardées, pixels entiers
        let s = fit_size(vec2(4000.0, 3000.0), vec2(800.0, 500.0), 1.25);
        assert!(s.y <= 500.0 + 0.01 && s.x <= 800.0 + 0.01);
        assert!(((s.x * 1.25) - (s.x * 1.25).round()).abs() < 1e-3);
        assert!((s.x / s.y - 4.0 / 3.0).abs() < 0.01);
    }
}
