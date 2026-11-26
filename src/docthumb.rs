//! Miniature de la première page d'un document Word ou d'une feuille Excel,
//! dessinée en pur Rust à partir de l'analyse d'office_parse.
//! À la taille d'une miniature, le texte n'est pas lisible : chaque mot devient
//! un trait de sa couleur et de sa taille, comme le rendu des miniatures de LibreOffice.

use crate::office_parse::{Block, DocModel, HAlign, Para, Rgb, Run, SheetModel, XKind};

pub struct Canvas {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Canvas {
    pub fn new(w: u32, h: u32, bg: Rgb) -> Self {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            rgba.extend_from_slice(&[bg.0, bg.1, bg.2, 255]);
        }
        Canvas { w, h, rgba }
    }

    fn blend(&mut self, x: i64, y: i64, c: Rgb, a: f32) {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 || a <= 0.0 {
            return;
        }
        let i = ((y as u32 * self.w + x as u32) * 4) as usize;
        let a = a.min(1.0);
        for (k, v) in [c.0, c.1, c.2].iter().enumerate() {
            let old = self.rgba[i + k] as f32;
            self.rgba[i + k] = (old + (*v as f32 - old) * a).round() as u8;
        }
    }

    /// Rectangle plein avec bords adoucis (coordonnées en pixels, fractionnaires)
    pub fn fill(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgb, alpha: f32) {
        let (x0, x1) = (x0.min(x1), x0.max(x1));
        let (y0, y1) = (y0.min(y1), y0.max(y1));
        if x1 <= 0.0 || y1 <= 0.0 || x0 >= self.w as f32 || y0 >= self.h as f32 {
            return;
        }
        for py in y0.floor() as i64..y1.ceil() as i64 {
            let cy = ((py as f32 + 1.0).min(y1) - (py as f32).max(y0)).clamp(0.0, 1.0);
            for px in x0.floor() as i64..x1.ceil() as i64 {
                let cx = ((px as f32 + 1.0).min(x1) - (px as f32).max(x0)).clamp(0.0, 1.0);
                self.blend(px, py, c, cx * cy * alpha);
            }
        }
    }

    pub fn hline(&mut self, x0: f32, x1: f32, y: f32, w: f32, c: Rgb) {
        self.fill(x0, y - w / 2.0, x1, y + w / 2.0, c, 1.0);
    }

    pub fn vline(&mut self, x: f32, y0: f32, y1: f32, w: f32, c: Rgb) {
        self.fill(x - w / 2.0, y0, x + w / 2.0, y1, c, 1.0);
    }
}

/// Largeur moyenne d'un caractère, en fraction de la taille de police
const CHAR_W: f32 = 0.5;

struct Word {
    len: usize,
    size: f32,
    color: Rgb,
    bold: bool,
}

/// Images du document décodées : identifiant -> (largeur, hauteur, RGBA)
pub type ImageSource<'a> = &'a dyn Fn(&str) -> Option<(u32, u32, Vec<u8>)>;

impl Canvas {
    /// Copie une image redimensionnée (échantillonnage moyen par zone)
    fn image(&mut self, x0: f32, y0: f32, w: f32, h: f32, img: &(u32, u32, Vec<u8>)) {
        let (iw, ih, data) = (img.0 as f32, img.1 as f32, &img.2);
        if w < 1.0 || h < 1.0 || iw < 1.0 || ih < 1.0 {
            return;
        }
        for py in y0.floor() as i64..(y0 + h).ceil() as i64 {
            for px in x0.floor() as i64..(x0 + w).ceil() as i64 {
                let sx0 = ((px as f32 - x0) / w * iw).max(0.0);
                let sy0 = ((py as f32 - y0) / h * ih).max(0.0);
                let sx1 = (((px + 1) as f32 - x0) / w * iw).min(iw).max(sx0 + 1.0);
                let sy1 = (((py + 1) as f32 - y0) / h * ih).min(ih).max(sy0 + 1.0);
                let (mut acc, mut n) = ([0f32; 4], 0f32);
                let step = ((sx1 - sx0).max(sy1 - sy0) / 4.0).max(1.0);
                let mut sy = sy0;
                while sy < sy1 {
                    let mut sx = sx0;
                    while sx < sx1 {
                        let i = ((sy as u32).min(img.1 - 1) * img.0 + (sx as u32).min(img.0 - 1)) as usize * 4;
                        for k in 0..4 {
                            acc[k] += data[i + k] as f32;
                        }
                        n += 1.0;
                        sx += step;
                    }
                    sy += step;
                }
                if n > 0.0 {
                    let c = Rgb((acc[0] / n) as u8, (acc[1] / n) as u8, (acc[2] / n) as u8);
                    self.blend(px, py, c, acc[3] / n / 255.0);
                }
            }
        }
    }
}

/// Dessine un paragraphe ; renvoie la nouvelle position verticale (en points).
fn para(cv: &mut Canvas, p: &Para, x0: f32, width: f32, mut y: f32, s: f32, y_max: f32, imgs: ImageSource) -> f32 {
    y += p.before;
    let mut words: Vec<Word> = Vec::new();
    let mut images: Vec<(&str, f32, f32)> = Vec::new();
    for r in &p.runs {
        match r {
            Run::Text { text, f } => {
                for w in text.split_whitespace() {
                    words.push(Word { len: w.chars().count(), size: f.size, color: f.color, bold: f.bold });
                }
            }
            Run::Image { rid, w, h } => images.push((rid.as_str(), *w, *h)),
        }
    }
    let x0 = x0 + p.indent;
    let width = (width - p.indent).max(20.0);

    if words.is_empty() && images.is_empty() {
        return y + p.base_size * 1.2 * p.line + p.after;
    }

    // Coupe en lignes
    let mut lines: Vec<Vec<&Word>> = vec![Vec::new()];
    let mut line_w = 0.0f32;
    for w in &words {
        let ww = w.len as f32 * w.size * if w.bold { CHAR_W * 1.08 } else { CHAR_W };
        let space = w.size * 0.27;
        let cur = lines.last_mut().unwrap();
        if !cur.is_empty() && line_w + space + ww > width {
            lines.push(vec![w]);
            line_w = ww;
        } else {
            if !cur.is_empty() {
                line_w += space;
            }
            line_w += ww;
            lines.last_mut().unwrap().push(w);
        }
    }

    for line in lines.iter().filter(|l| !l.is_empty()) {
        let size = line.iter().map(|w| w.size).fold(0.0f32, f32::max);
        let lh = size * 1.2 * p.line.max(0.8);
        if y + lh > y_max {
            return y_max + 1.0;
        }
        let total: f32 = line
            .iter()
            .enumerate()
            .map(|(i, w)| w.len as f32 * w.size * CHAR_W + if i > 0 { w.size * 0.27 } else { 0.0 })
            .sum();
        let mut x = match p.align {
            HAlign::Left => x0,
            HAlign::Center => x0 + (width - total) / 2.0,
            HAlign::Right => x0 + width - total,
        };
        let baseline = y + lh * 0.78;
        for (i, w) in line.iter().enumerate() {
            if i > 0 {
                x += w.size * 0.27;
            }
            let ww = w.len as f32 * w.size * if w.bold { CHAR_W * 1.08 } else { CHAR_W };
            // Trait à la hauteur des minuscules, plus épais pour le gras et les grands titres
            let th = w.size * if w.bold { 0.58 } else { 0.5 };
            let alpha = if w.bold || w.size >= 14.0 { 0.85 } else { 0.55 };
            cv.fill(x * s, (baseline - th) * s, (x + ww) * s, baseline * s, w.color, alpha);
            x += ww;
        }
        y += lh;
    }

    for (rid, iw, ih) in images {
        let k = if iw > width { width / iw } else { 1.0 };
        let (iw, ih) = (iw * k, ih * k);
        if y + ih > y_max {
            return y_max + 1.0;
        }
        let x = match p.align {
            HAlign::Left => x0,
            HAlign::Center => x0 + (width - iw) / 2.0,
            HAlign::Right => x0 + width - iw,
        };
        // L'image réelle si on sait la décoder, sinon une silhouette de paysage
        if cv.w > 0 {
            match imgs(rid) {
                Some(img) => cv.image(x * s, y * s, iw * s, ih * s, &img),
                None => {
                    cv.fill(x * s, y * s, (x + iw) * s, (y + ih) * s, Rgb(0xa6, 0xc3, 0xe0), 1.0);
                    cv.fill((x + iw * 0.15) * s, (y + ih * 0.55) * s, (x + iw * 0.85) * s, (y + ih * 0.9) * s, Rgb(0x6f, 0x9a, 0x6a), 0.9);
                }
            }
        }
        y += ih + 2.0;
    }
    y + p.after
}

/// Première page d'un document Word ; hauteur `out_h` pixels.
pub fn render_doc(d: &DocModel, out_h: u32, imgs: ImageSource) -> Canvas {
    let page_h = if d.page_h > 100.0 { d.page_h } else { 842.0 };
    let page_w = if d.page_w > 100.0 { d.page_w } else { 595.0 };
    let s = out_h as f32 / page_h;
    let out_w = (page_w * s).round().max(16.0) as u32;
    let mut cv = Canvas::new(out_w, out_h, Rgb::WHITE);
    let ml = d.margin_l.min(page_w * 0.3);
    let mr = d.margin_r.min(page_w * 0.3);
    let width = page_w - ml - mr;
    let y_max = page_h - d.margin_t.min(page_h * 0.2);
    let mut y = d.margin_t.min(page_h * 0.2);

    for b in &d.blocks {
        if y >= y_max {
            break;
        }
        match b {
            Block::Para(p) => y = para(&mut cv, p, ml, width, y, s, y_max, imgs),
            Block::PageBreak => break,
            Block::Table(rows) => {
                let ncols = rows.iter().map(|r| r.iter().map(|c| c.span.max(1)).sum::<usize>()).max().unwrap_or(1).max(1);
                let cw = width / ncols as f32;
                y += 3.0;
                for row in rows {
                    let top = y;
                    let mut bottom = top + 14.0;
                    let mut x = ml;
                    let mut cells = Vec::new();
                    for c in row {
                        let w = cw * c.span.max(1) as f32;
                        if let Some(f) = c.fill {
                            cells.push((x, w, Some(f)));
                        } else {
                            cells.push((x, w, None));
                        }
                        x += w;
                    }
                    // Fonds d'abord, puis le texte de chaque cellule
                    let mut heights = Vec::new();
                    for (c, (cx, w, _)) in row.iter().zip(cells.iter()) {
                        let mut probe = Canvas { w: 0, h: 0, rgba: Vec::new() };
                        let mut yy = top + 3.0;
                        for p in &c.paras {
                            yy = para(&mut probe, p, cx + 4.0, w - 8.0, yy, s, y_max, imgs);
                        }
                        heights.push(yy + 3.0);
                    }
                    for h in &heights {
                        bottom = bottom.max(*h);
                    }
                    let bottom = bottom.min(y_max);
                    for (cx, w, fill) in &cells {
                        if let Some(f) = fill {
                            cv.fill(cx * s, top * s, (cx + w) * s, bottom * s, *f, 1.0);
                        }
                    }
                    for (c, (cx, w, _)) in row.iter().zip(cells.iter()) {
                        let mut yy = top + 3.0;
                        for p in &c.paras {
                            yy = para(&mut cv, p, cx + 4.0, w - 8.0, yy, s, bottom, imgs);
                        }
                    }
                    let grey = Rgb(0x80, 0x80, 0x80);
                    let lw = (s * 0.75).max(0.6);
                    cv.hline(ml * s, (ml + width) * s, top * s, lw, grey);
                    cv.hline(ml * s, (ml + width) * s, bottom * s, lw, grey);
                    for (cx, w, _) in &cells {
                        cv.vline(cx * s, top * s, bottom * s, lw, grey);
                        cv.vline((cx + w) * s, top * s, bottom * s, lw, grey);
                    }
                    y = bottom;
                    if y >= y_max {
                        break;
                    }
                }
                y += 6.0;
            }
        }
    }
    cv
}

/// Coin supérieur gauche d'une feuille Excel, comme une page imprimée.
pub fn render_sheet(sh: &SheetModel, out_w: u32, out_h: u32) -> Canvas {
    let mut cv = Canvas::new(out_w, out_h, Rgb::WHITE);
    // Échelle : environ 8 colonnes standard dans la largeur
    let s = out_w as f32 / (8.0 * 69.0);
    let margin = 6.0;
    let col_x = |c: usize| -> f32 {
        let mut x = margin;
        for i in 0..c {
            if !sh.hidden_cols.contains(&i) {
                x += (sh.col_w.get(&i).copied().unwrap_or(sh.default_col_w) * 7.0 + 5.0) * s;
            }
        }
        x
    };
    let row_y = |r: usize| -> f32 {
        let mut y = margin;
        for i in 0..r {
            if !sh.hidden_rows.contains(&i) {
                y += sh.row_h.get(&i).copied().unwrap_or(sh.default_row_h) * 4.0 / 3.0 * s;
            }
        }
        y
    };
    let ncols = (0..60).take_while(|&c| col_x(c) < out_w as f32).count().max(1);
    let nrows = (0..200).take_while(|&r| row_y(r) < out_h as f32).count().max(1);

    // Quadrillage discret sur la zone utilisée
    let used_c = sh.ncols.clamp(1, ncols);
    let used_r = sh.nrows.clamp(1, nrows);
    let grid = Rgb(0xe3, 0xe3, 0xe3);
    for c in 0..=used_c {
        cv.vline(col_x(c), margin, row_y(used_r), 0.6, grid);
    }
    for r in 0..=used_r {
        cv.hline(margin, col_x(used_c), row_y(r), 0.6, grid);
    }

    let span = |r: usize, c: usize| -> (usize, usize) {
        sh.merges
            .iter()
            .find(|m| m[0] == r && m[1] == c)
            .map(|m| (m[2], m[3]))
            .unwrap_or((r, c))
    };
    for cell in sh.cells.iter().filter(|c| c.r < nrows && c.c < ncols) {
        let (r1, c1) = span(cell.r, cell.c);
        let (x0, y0, x1, y1) = (col_x(cell.c), row_y(cell.r), col_x(c1 + 1), row_y(r1 + 1));
        if let Some(f) = cell.st.fill {
            cv.fill(x0, y0, x1, y1, f, 1.0);
        }
        let b = &cell.st.border;
        for (i, side) in b.iter().enumerate() {
            if let Some(bd) = side {
                let w = (bd.width * 0.7).max(0.7);
                match i {
                    0 => cv.vline(x0, y0, y1, w, bd.color),
                    1 => cv.vline(x1, y0, y1, w, bd.color),
                    2 => cv.hline(x0, x1, y0, w, bd.color),
                    _ => cv.hline(x0, x1, y1, w, bd.color),
                }
            }
        }
        if cell.text.is_empty() {
            continue;
        }
        let size = cell.st.size * 4.0 / 3.0 * s;
        let tw = (cell.text.chars().count() as f32 * size * CHAR_W).min(if cell.kind == XKind::Text { out_w as f32 } else { x1 - x0 - 2.0 });
        let align = cell.st.halign.unwrap_or(match cell.kind {
            XKind::Number => HAlign::Right,
            XKind::Other => HAlign::Center,
            XKind::Text => HAlign::Left,
        });
        let (tx0, tx1) = match align {
            HAlign::Left => (x0 + 1.5, x0 + 1.5 + tw),
            HAlign::Center => ((x0 + x1 - tw) / 2.0, (x0 + x1 + tw) / 2.0),
            HAlign::Right => (x1 - 1.5 - tw, x1 - 1.5),
        };
        let th = size * if cell.st.bold { 0.6 } else { 0.5 };
        let base = y1 - (y1 - y0 - size) / 2.0 - size * 0.25;
        let color = cell.st.color.unwrap_or(Rgb::BLACK);
        cv.fill(tx0, base - th, tx1, base, color, if cell.st.bold { 0.85 } else { 0.6 });
    }
    cv
}
