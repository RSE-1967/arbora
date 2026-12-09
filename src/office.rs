//! Chargement (archive ZIP) et rendu egui des documents Word et Excel.
//! Le document est dessiné sur une page blanche, comme dans le logiciel d'origine.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align, Align2, Color32, FontFamily, FontId, Layout, Rect, Sense, Stroke,
    TextFormat,
};

use crate::office_parse::{self as op, Block, DocModel, FontKind, HAlign, Para, Rgb, Run, SheetModel, VAlign, XKind};

type Res<T> = Result<T, Box<dyn Error>>;

fn c32(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

fn read_text(a: &mut zip::ZipArchive<fs::File>, name: &str) -> Res<String> {
    let mut s = String::new();
    a.by_name(name)?.read_to_string(&mut s)?;
    Ok(s)
}

fn read_bytes(a: &mut zip::ZipArchive<fs::File>, name: &str) -> Res<Vec<u8>> {
    let mut v = Vec::new();
    a.by_name(name)?.read_to_end(&mut v)?;
    Ok(v)
}

/// Polices enregistrées dans theme.rs
fn family(kind: FontKind, bold: bool) -> FontFamily {
    match (kind, bold) {
        (FontKind::Mono, _) => FontFamily::Monospace,
        (FontKind::Serif, false) => FontFamily::Name("doc_serif".into()),
        (FontKind::Serif, true) => FontFamily::Name("doc_serif_b".into()),
        (_, false) => FontFamily::Name("doc".into()),
        (_, true) => FontFamily::Name("doc_b".into()),
    }
}

// ===========================================================================
// WORD
// ===========================================================================

pub struct RichDoc {
    pub model: DocModel,
    /// rId -> (uri, octets de l'image)
    pub images: HashMap<String, (String, Arc<[u8]>)>,
}

pub fn load_docx(path: &Path) -> Res<RichDoc> {
    let mut a = zip::ZipArchive::new(fs::File::open(path)?)?;
    let xml = read_text(&mut a, "word/document.xml")?;
    let styles = read_text(&mut a, "word/styles.xml").map(|s| op::DocStyles::parse(&s)).unwrap_or_default();
    let numbering = read_text(&mut a, "word/numbering.xml").map(|s| op::Numbering::parse(&s)).unwrap_or_default();
    let rels = read_text(&mut a, "word/_rels/document.xml.rels").map(|s| op::parse_rels(&s)).unwrap_or_default();
    let model = op::parse_document(&xml, &styles, &numbering);

    let mut images = HashMap::new();
    for rid in model.image_ids() {
        let Some(target) = rels.get(&rid) else { continue };
        let inner = op::resolve_target("word/", target);
        let ext = inner.rsplit('.').next().unwrap_or("").to_lowercase();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "tif" | "tiff") {
            continue; // EMF/WMF : formats Windows non pris en charge
        }
        if let Ok(bytes) = read_bytes(&mut a, &inner) {
            if bytes.len() < 25_000_000 {
                let uri = format!("bytes://docx/{}/{}", path.display(), inner);
                images.insert(rid, (uri, Arc::from(bytes)));
            }
        }
    }
    Ok(RichDoc { model, images })
}

/// Texte ou présentation LibreOffice (.odt, .odp), dans le même modèle que Word
pub fn load_odf_doc(path: &Path, presentation: bool) -> Res<RichDoc> {
    let mut a = zip::ZipArchive::new(fs::File::open(path)?)?;
    let content = read_text(&mut a, "content.xml")?;
    let styles = read_text(&mut a, "styles.xml").unwrap_or_default();
    let model = crate::odf::parse_doc(&content, &styles, presentation);
    // Les images sont désignées par leur chemin dans l'archive (Pictures/…)
    let mut images = HashMap::new();
    for href in model.image_ids() {
        let ext = href.rsplit('.').next().unwrap_or("").to_lowercase();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "tif" | "tiff") {
            continue;
        }
        if let Ok(bytes) = read_bytes(&mut a, &href) {
            if bytes.len() < 25_000_000 {
                let uri = format!("bytes://odf/{}/{}", path.display(), href);
                images.insert(href, (uri, Arc::from(bytes)));
            }
        }
    }
    Ok(RichDoc { model, images })
}

fn text_format(f: &op::RFmt, tk: f32, line: f32) -> TextFormat {
    let mut size = (f.size * tk).max(6.0);
    let valign = match f.vert {
        1 => {
            size *= 0.65;
            Align::TOP
        }
        -1 => {
            size *= 0.65;
            Align::BOTTOM
        }
        _ => Align::BOTTOM,
    };
    let color = c32(f.color);
    TextFormat {
        font_id: FontId::new(size, family(f.font, f.bold)),
        color,
        background: f.highlight.map(c32).unwrap_or(Color32::TRANSPARENT),
        italics: f.italic,
        underline: if f.underline { Stroke::new((size / 14.0).max(1.0), color) } else { Stroke::NONE },
        strikethrough: if f.strike { Stroke::new(1.0_f32, color) } else { Stroke::NONE },
        line_height: Some(f.size * tk * 1.17 * line.max(0.8)),
        valign,
        ..Default::default()
    }
}

fn layout_for(a: HAlign) -> Layout {
    match a {
        HAlign::Left => Layout::top_down(Align::Min),
        HAlign::Center => Layout::top_down(Align::Center),
        HAlign::Right => Layout::top_down(Align::Max),
    }
}

fn emit_text(ui: &mut egui::Ui, job: LayoutJob, p: &Para, width: f32, indent: f32) {
    if job.sections.is_empty() {
        return;
    }
    ui.horizontal_top(|ui| {
        ui.add_space(indent);
        ui.allocate_ui_with_layout(vec2(width, 0.0), layout_for(p.align), |ui| {
            ui.set_width(width);
            ui.add(egui::Label::new(job).wrap());
        });
    });
}

fn para_ui(ui: &mut egui::Ui, doc: &RichDoc, p: &Para, width: f32, k: f32, tk: f32) {
    ui.add_space(p.before * k);
    let indent = (p.indent * k).clamp(0.0, width * 0.6);
    let w = (width - indent).max(20.0);

    if p.runs.is_empty() {
        ui.add_space(p.base_size * tk * 1.17 * p.line.max(0.8));
    }

    let mut job = LayoutJob::default();
    job.wrap.max_width = w;
    let mut first_line = (p.first * k).max(0.0);
    for r in &p.runs {
        match r {
            Run::Text { text, f } => {
                let t = text.replace('\t', "    ");
                job.append(&t, first_line, text_format(f, tk, p.line));
                first_line = 0.0;
            }
            Run::Image { rid, w: iw, h: ih } => {
                let done = std::mem::take(&mut job);
                emit_text(ui, done, p, w, indent);
                job.wrap.max_width = w;
                if let Some((uri, bytes)) = doc.images.get(rid) {
                    let mut size = vec2(iw * k, ih * k);
                    if size.x > w {
                        size *= w / size.x;
                    }
                    if size.x > 1.0 && size.y > 1.0 {
                        ui.horizontal_top(|ui| {
                            ui.add_space(indent);
                            ui.allocate_ui_with_layout(vec2(w, size.y), layout_for(p.align), |ui| {
                                ui.set_width(w);
                                ui.add(
                                    egui::Image::from_bytes(uri.clone(), egui::load::Bytes::Shared(bytes.clone()))
                                        .fit_to_exact_size(size),
                                );
                            });
                        });
                    }
                }
            }
        }
    }
    emit_text(ui, job, p, w, indent);
    ui.add_space(p.after * k);
}

fn table_ui(ui: &mut egui::Ui, doc: &RichDoc, rows: &[Vec<op::Cell>], width: f32, k: f32, tk: f32) {
    let ncols = rows
        .iter()
        .map(|r| r.iter().map(|c| c.span.max(1)).sum::<usize>())
        .max()
        .unwrap_or(1)
        .max(1);
    let col_w = width / ncols as f32;
    let border = Color32::from_gray(120);
    let pad = (5.0 * k).max(2.0);
    ui.add_space(3.0 * k);
    for row in rows {
        let top = ui.cursor().top();
        let bg_idx = ui.painter().add(egui::Shape::Noop);
        let mut cells: Vec<(f32, f32, Option<Rgb>)> = Vec::new();
        let mut bottom = top;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for c in row {
                let w = col_w * c.span.max(1) as f32;
                let left = ui.cursor().left();
                let r = ui
                    .allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(w);
                        ui.add_space(pad * 0.6);
                        ui.horizontal_top(|ui| {
                            ui.add_space(pad);
                            ui.vertical(|ui| {
                                ui.set_width(w - 2.0 * pad);
                                for p in &c.paras {
                                    para_ui(ui, doc, p, w - 2.0 * pad, k, tk);
                                }
                            });
                        });
                        ui.add_space(pad * 0.4);
                    })
                    .response
                    .rect;
                cells.push((left, left + w, c.fill));
                bottom = bottom.max(r.bottom());
            }
        });
        let shapes: Vec<egui::Shape> = cells
            .iter()
            .filter_map(|(x0, x1, f)| {
                f.map(|f| egui::Shape::rect_filled(Rect::from_min_max(pos2(*x0, top), pos2(*x1, bottom)), 0.0, c32(f)))
            })
            .collect();
        ui.painter().set(bg_idx, egui::Shape::Vec(shapes));
        for (x0, x1, _) in &cells {
            ui.painter().rect_stroke(
                Rect::from_min_max(pos2(*x0, top), pos2(*x1, bottom)),
                0.0,
                Stroke::new(1.0_f32, border),
            );
        }
    }
    ui.add_space(6.0 * k);
}

pub fn show_docx(ui: &mut egui::Ui, doc: &RichDoc, large: bool) {
    let d = &doc.model;
    let avail = ui.available_width();
    let page_px = if large { avail.min(860.0) } else { avail };
    // k : pixels par point pour la page ; tk : idem pour le texte, avec un minimum lisible
    let k = page_px / d.page_w.max(100.0);
    let tk = k.max(if large { 0.9 } else { 0.78 });
    let ml = (d.margin_l * k).max(8.0);
    let mr = (d.margin_r * k).max(8.0);
    let mt = (d.margin_t * k).clamp(8.0, 60.0);
    let inner = (page_px - ml - mr).max(60.0);

    egui::ScrollArea::vertical()
        .max_height(if large { 640.0 } else { crate::preview::panel_height(ui.ctx()) })
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                egui::Frame::none()
                    .fill(Color32::WHITE)
                    .stroke(Stroke::new(1.0_f32, Color32::from_gray(190)))
                    .rounding(2.0)
                    .inner_margin(egui::Margin { left: ml, right: mr, top: mt, bottom: mt })
                    .show(ui, |ui| {
                        ui.set_width(inner);
                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            for b in &d.blocks {
                                match b {
                                    Block::Para(p) => para_ui(ui, doc, p, inner, k, tk),
                                    Block::Table(rows) => table_ui(ui, doc, rows, inner, k, tk),
                                    Block::PageBreak => {
                                        let (r, _) = ui.allocate_exact_size(vec2(inner, 20.0), Sense::hover());
                                        ui.painter().hline(
                                            r.x_range(),
                                            r.center().y,
                                            Stroke::new(1.0_f32, Color32::from_gray(200)),
                                        );
                                        ui.painter().text(
                                            r.center(),
                                            Align2::CENTER_CENTER,
                                            t!("  saut de page  "),
                                            FontId::proportional(10.0),
                                            Color32::from_gray(150),
                                        );
                                    }
                                }
                            }
                            if d.truncated {
                                ui.add_space(8.0);
                                ui.label(
                                    egui::RichText::new(t!("… suite du document non affichée"))
                                        .italics()
                                        .color(Color32::from_gray(120)),
                                );
                            }
                        });
                    });
            });
        });
}

// ===========================================================================
// EXCEL
// ===========================================================================

pub fn load_xlsx(path: &Path, sheet_idx: usize) -> Res<SheetModel> {
    let mut a = zip::ZipArchive::new(fs::File::open(path)?)?;
    let wb = read_text(&mut a, "xl/workbook.xml")?;
    let wb_rels = read_text(&mut a, "xl/_rels/workbook.xml.rels").unwrap_or_default();
    let mut sheets = op::parse_workbook(&wb, &wb_rels);
    if sheets.is_empty() {
        sheets.push((t!("Feuille1").into(), "xl/worksheets/sheet1.xml".into()));
    }
    let theme = read_text(&mut a, "xl/theme/theme1.xml")
        .map(|t| op::parse_theme(&t))
        .unwrap_or_else(|_| op::default_theme());
    let styles = read_text(&mut a, "xl/styles.xml")
        .map(|s| op::XStyles::parse(&s, &theme))
        .unwrap_or_default();
    let shared = read_text(&mut a, "xl/sharedStrings.xml")
        .map(|s| op::parse_shared_strings(&s))
        .unwrap_or_default();
    let idx = sheet_idx.min(sheets.len() - 1);
    let xml = read_text(&mut a, &sheets[idx].1)?;
    let names = sheets.into_iter().map(|s| s.0).collect();
    Ok(op::parse_sheet(&xml, &styles, &shared, names, idx))
}

/// Document Word 97-2003 (.doc) : texte, titres, tableaux, sans images
pub fn load_doc(path: &Path) -> Res<RichDoc> {
    let data = fs::read(path)?;
    let model = crate::legacy::parse_doc(&data)?;
    Ok(RichDoc { model, images: HashMap::new() })
}

/// Classeur Excel 97-2003 (.xls)
pub fn load_xls(path: &Path, sheet_idx: usize) -> Res<SheetModel> {
    let data = fs::read(path)?;
    Ok(crate::legacy::parse_xls(&data, sheet_idx)?)
}

/// Classeur LibreOffice (.ods), dans le même modèle qu'Excel
pub fn load_ods(path: &Path, sheet_idx: usize) -> Res<SheetModel> {
    let mut a = zip::ZipArchive::new(fs::File::open(path)?)?;
    let content = read_text(&mut a, "content.xml")?;
    let styles = read_text(&mut a, "styles.xml").unwrap_or_default();
    Ok(crate::odf::parse_sheet(&content, &styles, sheet_idx))
}

fn col_name(mut c: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push((b'A' + (c % 26) as u8) as char);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.iter().rev().collect()
}

/// Dessine la feuille. Renvoie l'index de la feuille choisie dans les onglets.
pub fn show_sheet(ui: &mut egui::Ui, s: &SheetModel, large: bool) -> Option<usize> {
    let mut nav = None;
    let z = if large { 1.0 } else { 0.8 };
    let ncols = s.ncols.max(if large { 10 } else { 6 }).min(op::MAX_COLS);
    let nrows = s.nrows.max(if large { 24 } else { 18 }).min(op::MAX_ROWS);
    let hdr_w = 36.0 * z;
    let hdr_h = 20.0 * z;

    // Positions des colonnes et des lignes (largeur Excel en caractères -> pixels)
    let mut xs = vec![0.0f32];
    for c in 0..ncols {
        let w = if s.hidden_cols.contains(&c) {
            0.0
        } else {
            (s.col_w.get(&c).copied().unwrap_or(s.default_col_w) * 7.0 + 5.0) * z
        };
        xs.push(xs[c] + w);
    }
    let mut ys = vec![0.0f32];
    for r in 0..nrows {
        let h = if s.hidden_rows.contains(&r) {
            0.0
        } else {
            s.row_h.get(&r).copied().unwrap_or(s.default_row_h) * 4.0 / 3.0 * z
        };
        ys.push(ys[r] + h);
    }

    let mut merged_tl: HashMap<(usize, usize), (usize, usize)> = HashMap::new();
    let mut covered: HashSet<(usize, usize)> = HashSet::new();
    for m in &s.merges {
        let [r0, c0, r1, c1] = *m;
        if r0 >= nrows || c0 >= ncols {
            continue;
        }
        merged_tl.insert((r0, c0), (r1.min(nrows - 1), c1.min(ncols - 1)));
        for r in r0..=r1.min(nrows - 1) {
            for c in c0..=c1.min(ncols - 1) {
                if (r, c) != (r0, c0) {
                    covered.insert((r, c));
                }
            }
        }
    }
    let filled: HashSet<(usize, usize)> =
        s.cells.iter().filter(|c| !c.text.is_empty()).map(|c| (c.r, c.c)).collect();

    let total = vec2(hdr_w + xs[ncols], hdr_h + ys[nrows]);
    let grid = Color32::from_gray(218);
    let head_bg = Color32::from_gray(242);
    let head_fg = Color32::from_gray(90);

    egui::ScrollArea::both()
        .max_height(if large { 600.0 } else { crate::preview::panel_height(ui.ctx()) })
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(total, Sense::hover());
            let painter = ui.painter_at(rect);
            let o = rect.min + vec2(hdr_w, hdr_h);
            let cell_rect = |r: usize, c: usize| -> Rect {
                let (r1, c1) = merged_tl.get(&(r, c)).copied().unwrap_or((r, c));
                Rect::from_min_max(o + vec2(xs[c], ys[r]), o + vec2(xs[c1 + 1], ys[r1 + 1]))
            };

            painter.rect_filled(rect, 0.0, Color32::WHITE);
            painter.rect_filled(Rect::from_min_size(rect.min, vec2(total.x, hdr_h)), 0.0, head_bg);
            painter.rect_filled(Rect::from_min_size(rect.min, vec2(hdr_w, total.y)), 0.0, head_bg);

            // Quadrillage
            for x in &xs {
                painter.vline(o.x + x, rect.y_range(), Stroke::new(1.0_f32, grid));
            }
            for y in &ys {
                painter.hline(rect.x_range(), o.y + y, Stroke::new(1.0_f32, grid));
            }
            painter.vline(o.x, rect.y_range(), Stroke::new(1.0_f32, Color32::from_gray(190)));
            painter.hline(rect.x_range(), o.y, Stroke::new(1.0_f32, Color32::from_gray(190)));

            // En-têtes A, B, C… et 1, 2, 3…
            let hf = FontId::proportional(11.0 * z);
            for c in 0..ncols {
                if xs[c + 1] - xs[c] > 4.0 {
                    let center = pos2(o.x + (xs[c] + xs[c + 1]) / 2.0, rect.top() + hdr_h / 2.0);
                    painter.text(center, Align2::CENTER_CENTER, col_name(c), hf.clone(), head_fg);
                }
            }
            for r in 0..nrows {
                if ys[r + 1] - ys[r] > 4.0 {
                    let center = pos2(rect.left() + hdr_w / 2.0, o.y + (ys[r] + ys[r + 1]) / 2.0);
                    painter.text(center, Align2::CENTER_CENTER, (r + 1).to_string(), hf.clone(), head_fg);
                }
            }

            let visible = |c: &op::XCell| c.r < nrows && c.c < ncols && !covered.contains(&(c.r, c.c));

            // Fonds : cellules colorées, et blanc sur les zones fusionnées pour masquer le quadrillage
            for (&(r, c), _) in &merged_tl {
                painter.rect_filled(cell_rect(r, c).shrink(0.5), 0.0, Color32::WHITE);
            }
            for cell in s.cells.iter().filter(|c| visible(c)) {
                if let Some(f) = cell.st.fill {
                    painter.rect_filled(cell_rect(cell.r, cell.c), 0.0, c32(f));
                }
            }

            // Bordures
            for cell in s.cells.iter().filter(|c| visible(c)) {
                let r = cell_rect(cell.r, cell.c);
                let b = &cell.st.border;
                if let Some(x) = b[0] {
                    painter.vline(r.left(), r.y_range(), Stroke::new(x.width, c32(x.color)));
                }
                if let Some(x) = b[1] {
                    painter.vline(r.right(), r.y_range(), Stroke::new(x.width, c32(x.color)));
                }
                if let Some(x) = b[2] {
                    painter.hline(r.x_range(), r.top(), Stroke::new(x.width, c32(x.color)));
                }
                if let Some(x) = b[3] {
                    painter.hline(r.x_range(), r.bottom(), Stroke::new(x.width, c32(x.color)));
                }
            }

            // Textes
            for cell in s.cells.iter().filter(|c| visible(c) && !c.text.is_empty()) {
                let r = cell_rect(cell.r, cell.c);
                let st = &cell.st;
                let align = st.halign.unwrap_or(match cell.kind {
                    XKind::Number => HAlign::Right,
                    XKind::Other => HAlign::Center,
                    XKind::Text => HAlign::Left,
                });
                // Un texte aligné à gauche déborde sur les cellules vides à sa droite, comme dans Excel
                let mut clip = r;
                if align == HAlign::Left && !st.wrap && cell.kind == XKind::Text && !merged_tl.contains_key(&(cell.r, cell.c)) {
                    let mut c = cell.c + 1;
                    while c < ncols && !filled.contains(&(cell.r, c)) && !covered.contains(&(cell.r, c)) {
                        clip.max.x = o.x + xs[c + 1];
                        c += 1;
                    }
                }
                let size = (st.size * 4.0 / 3.0 * z).max(7.0);
                let color = st.color.map(c32).unwrap_or(Color32::BLACK);
                let fmt = TextFormat {
                    font_id: FontId::new(size, family(st.font, st.bold)),
                    color,
                    italics: st.italic,
                    underline: if st.underline { Stroke::new(1.0_f32, color) } else { Stroke::NONE },
                    strikethrough: if st.strike { Stroke::new(1.0_f32, color) } else { Stroke::NONE },
                    ..Default::default()
                };
                let mut job = LayoutJob::single_section(cell.text.clone(), fmt);
                job.wrap.max_width = if st.wrap { (r.width() - 6.0).max(10.0) } else { f32::INFINITY };
                let galley = painter.layout_job(job);
                let gs = galley.size();
                let x = match align {
                    HAlign::Left => r.left() + 3.0,
                    HAlign::Center => r.center().x - gs.x / 2.0,
                    HAlign::Right => r.right() - 3.0 - gs.x,
                };
                let y = match st.valign {
                    VAlign::Top => r.top() + 2.0,
                    VAlign::Center => r.center().y - gs.y / 2.0,
                    VAlign::Bottom => r.bottom() - 2.0 - gs.y,
                };
                painter.with_clip_rect(clip.intersect(rect)).galley(pos2(x, y), galley, color);
            }
        });

    // Onglets des feuilles
    if s.names.len() > 1 || s.truncated {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (i, n) in s.names.iter().enumerate() {
                if ui.selectable_label(i == s.current, n.as_str()).clicked() && i != s.current {
                    nav = Some(i);
                }
            }
            if s.truncated {
                ui.label(egui::RichText::new(t!("(aperçu limité)")).weak());
            }
        });
    }
    nav
}
