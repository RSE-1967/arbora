//! Anciens formats Microsoft Office (97-2003) : Word .doc et Excel .xls.
//!
//! Ces fichiers sont des « conteneurs OLE2 » (Compound File Binary) : un petit système
//! de fichiers dans le fichier, avec ses secteurs et sa table d'allocation. On y lit
//! le flux `WordDocument` (et `0Table`/`1Table`) pour Word, `Workbook` (ou `Book`
//! pour Excel 95) pour Excel. Tout est lu en pur Rust, sans dépendance.
//!
//! Le résultat va dans les mêmes modèles que .docx et .xlsx (`DocModel`, `SheetModel`)
//! et s'affiche avec les mêmes fonctions. Pour Word, seul le texte est repris
//! (paragraphes, tableaux, sauts de page), sans la mise en forme des caractères.

use std::collections::HashMap;

use crate::office_parse::{
    builtin_format, classify_font, format_number, Block, Border, Cell, DocModel, FontKind, HAlign, Para, RFmt, Rgb, Run,
    SheetModel, VAlign, XCell, XKind, XStyle, MAX_COLS, MAX_ROWS,
};

type Res<T> = Result<T, String>;

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

// ===========================================================================
// Conteneur OLE2 (Compound File Binary)
// ===========================================================================

const END_OF_CHAIN: u32 = 0xFFFF_FFFE;
const FREE: u32 = 0xFFFF_FFFF;

pub struct Cfb<'a> {
    data: &'a [u8],
    sector: usize,
    fat: Vec<u32>,
    minifat: Vec<u32>,
    ministream: Vec<u8>,
    cutoff: u32,
    /// (nom, premier secteur, taille)
    entries: Vec<(String, u32, u64)>,
}

impl<'a> Cfb<'a> {
    pub fn open(data: &'a [u8]) -> Res<Self> {
        if data.len() < 512 || data[..8] != [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1] {
            return Err(t!("ce n'est pas un document Office 97-2003").into());
        }
        let shift = u16_at(data, 0x1E).unwrap_or(9);
        if !(9..=12).contains(&shift) {
            return Err(t!("en-tête OLE2 invalide").into());
        }
        let sector = 1usize << shift;
        let n_fat = u32_at(data, 0x2C).unwrap_or(0) as usize;
        let first_dir = u32_at(data, 0x30).unwrap_or(END_OF_CHAIN);
        let cutoff = u32_at(data, 0x38).unwrap_or(4096);
        let first_minifat = u32_at(data, 0x3C).unwrap_or(END_OF_CHAIN);
        let mut difat_next = u32_at(data, 0x44).unwrap_or(END_OF_CHAIN);

        // Liste des secteurs de la table d'allocation (DIFAT)
        let mut fat_sectors: Vec<u32> = (0..109).filter_map(|i| u32_at(data, 0x4C + i * 4)).filter(|&s| s < 0xFFFF_FFFA).collect();
        let mut guard = 0;
        while difat_next < 0xFFFF_FFFA && guard < 10_000 {
            let off = (difat_next as usize + 1) * sector;
            let Some(block) = data.get(off..off + sector) else { break };
            let per = sector / 4 - 1;
            fat_sectors.extend((0..per).filter_map(|i| u32_at(block, i * 4)).filter(|&s| s < 0xFFFF_FFFA));
            difat_next = u32_at(block, per * 4).unwrap_or(END_OF_CHAIN);
            guard += 1;
        }
        fat_sectors.truncate(n_fat.max(fat_sectors.len().min(n_fat.max(1))));

        let mut fat = Vec::new();
        for s in &fat_sectors {
            let off = (*s as usize + 1) * sector;
            if let Some(block) = data.get(off..off + sector) {
                fat.extend((0..sector / 4).filter_map(|i| u32_at(block, i * 4)));
            }
        }
        let mut cfb = Cfb { data, sector, fat, minifat: Vec::new(), ministream: Vec::new(), cutoff, entries: Vec::new() };

        // Répertoire : entrées de 128 octets
        let dir = cfb.chain(first_dir, u64::MAX);
        let mut root: Option<(u32, u64)> = None;
        for e in dir.chunks_exact(128) {
            let len = u16_at(e, 0x40).unwrap_or(0) as usize;
            let kind = e[0x42];
            if len < 2 || len > 64 || kind == 0 {
                continue;
            }
            let name: String = char::decode_utf16((0..len / 2 - 1).filter_map(|i| u16_at(e, i * 2))).map(|c| c.unwrap_or('?')).collect();
            let start = u32_at(e, 0x74).unwrap_or(END_OF_CHAIN);
            let size = u32_at(e, 0x78).unwrap_or(0) as u64;
            if kind == 5 {
                root = Some((start, size));
            } else if kind == 2 {
                cfb.entries.push((name, start, size));
            }
        }
        cfb.minifat = cfb.chain(first_minifat, u64::MAX).chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        if let Some((start, size)) = root {
            cfb.ministream = cfb.chain(start, size);
        }
        Ok(cfb)
    }

    /// Contenu d'une chaîne de secteurs, limité à `size` octets
    fn chain(&self, start: u32, size: u64) -> Vec<u8> {
        let mut out = Vec::new();
        let mut s = start;
        let mut seen = 0usize;
        while s != END_OF_CHAIN && s != FREE && (out.len() as u64) < size && seen <= self.fat.len() {
            let off = (s as usize + 1) * self.sector;
            match self.data.get(off..off + self.sector) {
                Some(b) => out.extend_from_slice(b),
                None => break,
            }
            s = self.fat.get(s as usize).copied().unwrap_or(END_OF_CHAIN);
            seen += 1;
        }
        if size != u64::MAX {
            out.truncate(size as usize);
        }
        out
    }

    fn mini_chain(&self, start: u32, size: u64) -> Vec<u8> {
        let mut out = Vec::new();
        let mut s = start;
        let mut seen = 0usize;
        while s != END_OF_CHAIN && s != FREE && (out.len() as u64) < size && seen <= self.minifat.len() {
            let off = s as usize * 64;
            match self.ministream.get(off..off + 64) {
                Some(b) => out.extend_from_slice(b),
                None => break,
            }
            s = self.minifat.get(s as usize).copied().unwrap_or(END_OF_CHAIN);
            seen += 1;
        }
        out.truncate(size as usize);
        out
    }

    /// Flux du conteneur par son nom (sans tenir compte des majuscules)
    pub fn stream(&self, name: &str) -> Option<Vec<u8>> {
        let (_, start, size) = self.entries.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(name))?;
        Some(if *size < self.cutoff as u64 { self.mini_chain(*start, *size) } else { self.chain(*start, *size) })
    }
}

/// Windows-1252 (texte « compressé » de Word, chaînes 8 bits d'Excel)
fn cp1252(b: u8) -> char {
    const HIGH: [u16; 32] = [
        0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F, 0x90,
        0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
    ];
    if (0x80..0xA0).contains(&b) {
        char::from_u32(HIGH[(b - 0x80) as usize] as u32).unwrap_or('?')
    } else {
        b as char
    }
}

// ===========================================================================
// Word 97-2003 (.doc)
// ===========================================================================

/// Propriétés d'un paragraphe utiles à l'aperçu
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PInfo {
    pub in_table: bool,
    /// Marque de fin de ligne de tableau
    pub row_end: bool,
    /// Niveau de titre (styles « Titre 1 » à « Titre 9 »)
    pub heading: Option<u8>,
    /// Saut de page avant le paragraphe
    pub page_before: bool,
    pub align: HAlign,
}

/// Propriétés des paragraphes (PAPX) : plages de positions dans le flux et propriétés
fn papx_runs(wd: &[u8], table: &[u8], blob: usize) -> Vec<(u32, u32, PInfo)> {
    let mut out = Vec::new();
    let (Some(fc), Some(lcb)) = (u32_at(wd, blob + 13 * 8), u32_at(wd, blob + 13 * 8 + 4)) else { return out };
    let Some(plc) = table.get(fc as usize..(fc + lcb) as usize) else { return out };
    let n = plc.len().saturating_sub(4) / 8;
    for k in 0..n {
        let pn = u32_at(plc, (n + 1) * 4 + k * 4).unwrap_or(0) & 0x3F_FFFF;
        let Some(page) = wd.get(pn as usize * 512..pn as usize * 512 + 512) else { continue };
        let crun = page[511] as usize;
        for i in 0..crun {
            let (Some(a), Some(b)) = (u32_at(page, i * 4), u32_at(page, (i + 1) * 4)) else { break };
            let boff = page.get(4 * (crun + 1) + i * 13).copied().unwrap_or(0) as usize * 2;
            let mut info = PInfo::default();
            if boff > 0 && boff < 511 {
                let cb = page[boff] as usize;
                let (start, len) = if cb != 0 { (boff + 1, 2 * cb - 1) } else { (boff + 2, 2 * page.get(boff + 1).copied().unwrap_or(0) as usize) };
                if let Some(px) = page.get(start..(start + len).min(511)) {
                    let istd = u16_at(px, 0).unwrap_or(0);
                    if (1..=9).contains(&istd) {
                        info.heading = Some(istd as u8);
                    }
                    read_sprms(&px[2.min(px.len())..], &mut info);
                }
            }
            out.push((a, b, info));
        }
    }
    out.sort_by_key(|r| r.0);
    out
}

/// Opérations de mise en forme (sprm) d'un paragraphe
fn read_sprms(mut g: &[u8], info: &mut PInfo) {
    while g.len() >= 2 {
        let sprm = u16::from_le_bytes([g[0], g[1]]);
        let size = match sprm >> 13 {
            0 | 1 => 1,
            2 | 4 | 5 => 2,
            3 => 4,
            7 => 3,
            _ => {
                // Taille variable : premier octet (cas particulier des tabulations)
                let n = g.get(2).copied().unwrap_or(0) as usize;
                if sprm == 0xC615 && n == 255 {
                    break;
                }
                n + 1
            }
        };
        let op = &g[2..(2 + size).min(g.len())];
        let v = op.first().copied().unwrap_or(0);
        match sprm {
            0x2416 => info.in_table = v != 0,
            0x2417 => info.row_end = v != 0,
            0x2407 => info.page_before = v != 0,
            0x6649 => info.in_table |= u32_at(op, 0).unwrap_or(0) > 0,
            0x2403 | 0x2461 => {
                info.align = match v {
                    1 => HAlign::Center,
                    2 => HAlign::Right,
                    _ => HAlign::Left,
                }
            }
            _ => {}
        }
        if 2 + size > g.len() {
            break;
        }
        g = &g[2 + size..];
    }
}

/// Texte du document principal, lu à travers la table des morceaux (piece table),
/// avec la position de chaque caractère dans le flux et les propriétés de paragraphe
fn doc_text(cfb: &Cfb) -> Res<(Vec<(char, u32)>, Vec<(u32, u32, PInfo)>)> {
    let wd = cfb.stream("WordDocument").ok_or(t!("flux WordDocument absent"))?;
    if u16_at(&wd, 0) != Some(0xA5EC) {
        return Err(t!("document Word trop ancien (avant Word 97)").into());
    }
    let flags = u16_at(&wd, 0x0A).unwrap_or(0);
    if flags & 0x0100 != 0 {
        return Err(t!("document protégé par un mot de passe").into());
    }
    let table = cfb.stream(if flags & 0x0200 != 0 { "1Table" } else { "0Table" }).ok_or(t!("table du document absente"))?;

    // FIB : FibBase (32 octets), puis tableaux de mots, d'entiers longs et de paires
    let csw = u16_at(&wd, 32).ok_or(t!("FIB tronqué"))? as usize;
    let lw = 34 + csw * 2;
    let cslw = u16_at(&wd, lw).ok_or(t!("FIB tronqué"))? as usize;
    let ccp_text = u32_at(&wd, lw + 2 + 12).unwrap_or(0) as usize;
    let blob = lw + 2 + cslw * 4 + 2;
    let fc_clx = u32_at(&wd, blob + 33 * 8).ok_or(t!("FIB tronqué"))? as usize;
    let lcb_clx = u32_at(&wd, blob + 33 * 8 + 4).unwrap_or(0) as usize;
    let clx = table.get(fc_clx..fc_clx + lcb_clx).ok_or(t!("table des morceaux absente"))?;

    // Clx : blocs Prc (0x01) à sauter, puis Pcdt (0x02)
    let mut i = 0;
    while i < clx.len() && clx[i] == 0x01 {
        i += 3 + u16_at(clx, i + 1).unwrap_or(0) as usize;
    }
    if clx.get(i) != Some(&0x02) {
        return Err(t!("table des morceaux illisible").into());
    }
    let lcb = u32_at(clx, i + 1).unwrap_or(0) as usize;
    let plc = clx.get(i + 5..i + 5 + lcb).ok_or(t!("table des morceaux tronquée"))?;
    let n = plc.len().saturating_sub(4) / 12;
    let runs = papx_runs(&wd, &table, blob);
    let mut out = Vec::with_capacity(ccp_text.min(2_000_000));
    for k in 0..n {
        let cp0 = u32_at(plc, k * 4).unwrap_or(0) as usize;
        let cp1 = u32_at(plc, (k + 1) * 4).unwrap_or(0) as usize;
        if cp0 >= ccp_text {
            break;
        }
        let count = cp1.min(ccp_text).saturating_sub(cp0);
        let pcd = (n + 1) * 4 + k * 8;
        let fc = u32_at(plc, pcd + 2).unwrap_or(0);
        if fc & 0x4000_0000 != 0 {
            let start = ((fc & 0x3FFF_FFFF) / 2) as usize;
            if let Some(b) = wd.get(start..start + count) {
                out.extend(b.iter().enumerate().map(|(j, &c)| (cp1252(c), (start + j) as u32)));
            }
        } else {
            let start = fc as usize;
            if let Some(b) = wd.get(start..start + count * 2) {
                out.extend(b.chunks_exact(2).enumerate().map(|(j, c)| {
                    let ch = char::from_u32(u16::from_le_bytes([c[0], c[1]]) as u32).unwrap_or('?');
                    (ch, (start + j * 2) as u32)
                }));
            }
        }
        if out.len() > 2_000_000 {
            break;
        }
    }
    Ok((out, runs))
}

fn para(text: String, info: PInfo) -> Para {
    let (size, bold) = match info.heading {
        Some(1) => (16.0, true),
        Some(2) => (14.0, true),
        Some(_) => (12.0, true),
        None => (11.0, false),
    };
    let f = RFmt {
        bold,
        italic: false,
        underline: false,
        strike: false,
        size,
        color: Rgb::BLACK,
        highlight: None,
        font: if info.heading.is_some() { FontKind::Sans } else { FontKind::Serif },
        vert: 0,
    };
    Para {
        runs: if text.is_empty() { Vec::new() } else { vec![Run::Text { text, f }] },
        align: info.align,
        before: if info.heading.is_some() { 12.0 } else { 0.0 },
        after: 6.0,
        indent: 0.0,
        first: 0.0,
        line: 1.15,
        base_size: size,
        heading: info.heading,
    }
}

/// Construit le document à partir du texte brut de Word. Marques utilisées :
/// \r fin de paragraphe, \x07 fin de cellule (deux de suite : fin de ligne),
/// \x0C saut de page, \x0B retour à la ligne, \x13 \x14 \x15 champs (on garde le
/// résultat affiché, pas le code du champ).
/// `props(i)` donne les propriétés du paragraphe qui se termine au caractère `i`
/// (None si le document n'en a pas : on devine alors d'après le texte).
pub fn doc_model(chars: &[char], props: &dyn Fn(usize) -> Option<PInfo>) -> DocModel {
    let mut doc = DocModel {
        blocks: Vec::new(),
        page_w: 595.0,
        page_h: 842.0,
        margin_l: 70.9,
        margin_r: 70.9,
        margin_t: 70.9,
        truncated: false,
    };
    let mut cur = String::new();
    // Profondeur des champs, et pour chacun : on est dans le résultat ?
    let mut fields: Vec<bool> = Vec::new();
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    let mut row: Vec<Cell> = Vec::new();
    let mut cell: Vec<Para> = Vec::new();
    let mut cell_just_closed = false;

    let flush_table = |doc: &mut DocModel, rows: &mut Vec<Vec<Cell>>| {
        if !rows.is_empty() {
            doc.blocks.push(Block::Table(std::mem::take(rows)));
        }
    };

    for (i, &c) in chars.iter().enumerate() {
        if doc.blocks.len() >= 600 {
            doc.truncated = true;
            break;
        }
        match c {
            '\u{13}' => fields.push(false),
            '\u{14}' => {
                if let Some(f) = fields.last_mut() {
                    *f = true;
                }
            }
            '\u{15}' => {
                fields.pop();
            }
            // Code d'un champ (« PAGE », « HYPERLINK … ») : invisible
            _ if fields.last() == Some(&false) => {}
            '\u{07}' => {
                let info = props(i);
                // Fin de ligne : propriété « ttp », ou à défaut deux marques de suite
                let row_end = info.map_or(cell_just_closed, |p| p.row_end);
                if row_end {
                    if !cur.is_empty() || !cell.is_empty() {
                        cell.push(para(std::mem::take(&mut cur), info.unwrap_or_default()));
                        row.push(Cell { paras: std::mem::take(&mut cell), span: 1, fill: None });
                    }
                    rows.push(std::mem::take(&mut row));
                    cell_just_closed = false;
                } else {
                    cell.push(para(std::mem::take(&mut cur), info.unwrap_or_default()));
                    row.push(Cell { paras: std::mem::take(&mut cell), span: 1, fill: None });
                    cell_just_closed = true;
                }
            }
            '\r' => {
                cell_just_closed = false;
                let info = props(i);
                let in_cell = match info {
                    Some(p) => p.in_table,
                    // Sans propriétés : dans un tableau si une fin de cellule arrive avant
                    // la prochaine fin de paragraphe (cellule de plusieurs paragraphes)
                    None => chars[i + 1..].iter().find(|&&x| x == '\r' || x == '\u{07}') == Some(&'\u{07}'),
                };
                let info = info.unwrap_or_default();
                if in_cell {
                    cell.push(para(std::mem::take(&mut cur), info));
                } else {
                    flush_table(&mut doc, &mut rows);
                    if info.page_before && !doc.blocks.is_empty() {
                        doc.blocks.push(Block::PageBreak);
                    }
                    doc.blocks.push(Block::Para(para(std::mem::take(&mut cur), info)));
                }
            }
            '\u{0C}' => {
                flush_table(&mut doc, &mut rows);
                if !cur.is_empty() {
                    doc.blocks.push(Block::Para(para(std::mem::take(&mut cur), PInfo::default())));
                }
                doc.blocks.push(Block::PageBreak);
            }
            '\u{0B}' => cur.push('\n'),
            '\t' => cur.push_str("    "),
            '\u{1E}' => cur.push('-'),
            '\u{A0}' => cur.push(' '),
            c if (c as u32) < 0x20 => {}
            c => cur.push(c),
        }
    }
    if !row.is_empty() {
        rows.push(row);
    }
    flush_table(&mut doc, &mut rows);
    if !cur.trim().is_empty() {
        doc.blocks.push(Block::Para(para(cur, PInfo::default())));
    }
    // Pas de saut de page en toute fin de document
    while matches!(doc.blocks.last(), Some(Block::PageBreak)) {
        doc.blocks.pop();
    }
    doc
}

pub fn parse_doc(data: &[u8]) -> Res<DocModel> {
    let cfb = Cfb::open(data)?;
    let (text, runs) = doc_text(&cfb)?;
    let chars: Vec<char> = text.iter().map(|t| t.0).collect();
    // Propriétés du paragraphe qui contient le caractère (recherche dichotomique)
    let props = |i: usize| -> Option<PInfo> {
        if runs.is_empty() {
            return None;
        }
        let fc = text.get(i)?.1;
        let k = runs.partition_point(|r| r.0 <= fc).checked_sub(1)?;
        let (a, b, info) = runs[k];
        (fc >= a && fc < b).then_some(info)
    };
    Ok(doc_model(&chars, &props))
}

// ===========================================================================
// Excel 97-2003 (.xls, BIFF8 ; BIFF5 pour Excel 95)
// ===========================================================================

/// Palette par défaut d'Excel (indices 8 à 63)
const PALETTE: [u32; 56] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080,
    0x008080, 0xC0C0C0, 0x808080, 0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF,
    0xFFFF00, 0x00FFFF, 0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF,
    0xFFCC99, 0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300,
    0x993300, 0x993366, 0x333399, 0x333333,
];

struct Font {
    size: f32,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: u16,
    kind: FontKind,
}

#[derive(Clone, Copy, Default)]
struct Xf {
    font: u16,
    fmt: u16,
    halign: u8,
    valign: u8,
    wrap: bool,
    borders: [u8; 4],
    border_colors: [u16; 4],
    pattern: u8,
    fore: u16,
}

/// Enregistrements BIFF : (type, données), les CONTINUE restant séparés
fn records(stream: &[u8]) -> Vec<(u16, &[u8])> {
    let mut v = Vec::new();
    let mut i = 0;
    while i + 4 <= stream.len() {
        let t = u16_at(stream, i).unwrap_or(0);
        let len = u16_at(stream, i + 2).unwrap_or(0) as usize;
        let end = (i + 4 + len).min(stream.len());
        v.push((t, &stream[i + 4..end]));
        i += 4 + len;
    }
    v
}

/// Lecture d'une chaîne qui peut se poursuivre dans des enregistrements CONTINUE.
/// À chaque nouveau morceau, un octet indique si les caractères sont sur 1 ou 2 octets.
struct Reader<'a> {
    segs: Vec<&'a [u8]>,
    seg: usize,
    pos: usize,
}

impl<'a> Reader<'a> {
    fn cur(&mut self) -> Option<&'a [u8]> {
        while self.seg < self.segs.len() && self.pos >= self.segs[self.seg].len() {
            self.seg += 1;
            self.pos = 0;
        }
        self.segs.get(self.seg).copied()
    }

    fn u8(&mut self) -> Option<u8> {
        let s = self.cur()?;
        let v = s[self.pos];
        self.pos += 1;
        Some(v)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes([self.u8()?, self.u8()?]))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes([self.u8()?, self.u8()?, self.u8()?, self.u8()?]))
    }

    fn skip(&mut self, mut n: usize) {
        while n > 0 {
            let Some(s) = self.cur() else { return };
            let take = n.min(s.len() - self.pos);
            self.pos += take;
            n -= take;
        }
    }

    /// Caractères d'une chaîne ; `wide` change au début d'un enregistrement CONTINUE
    fn chars(&mut self, n: usize, mut wide: bool) -> Option<String> {
        let mut out = String::with_capacity(n);
        let mut left = n;
        while left > 0 {
                if self.pos >= self.segs.get(self.seg)?.len() {
                self.seg += 1;
                self.pos = 0;
                wide = self.u8()? & 1 != 0;
                continue;
            }
            if wide {
                let c = self.u16()?;
                out.push(char::from_u32(c as u32).unwrap_or('?'));
            } else {
                out.push(cp1252(self.u8()?));
            }
            left -= 1;
        }
        Some(out)
    }

    /// XLUnicodeRichExtendedString (table des chaînes partagées)
    fn rich_string(&mut self) -> Option<String> {
        let cch = self.u16()? as usize;
        let flags = self.u8()?;
        let runs = if flags & 0x08 != 0 { self.u16()? as usize } else { 0 };
        let ext = if flags & 0x04 != 0 { self.u32()? as usize } else { 0 };
        let s = self.chars(cch, flags & 1 != 0)?;
        self.skip(runs * 4 + ext);
        Some(s)
    }
}

/// Chaîne courte dans un seul enregistrement : longueur sur 1 ou 2 octets
fn short_string(b: &[u8], at: usize, len16: bool, biff5: bool) -> String {
    let (n, mut i) = if len16 {
        (u16_at(b, at).unwrap_or(0) as usize, at + 2)
    } else {
        (*b.get(at).unwrap_or(&0) as usize, at + 1)
    };
    let wide = if biff5 {
        false
    } else {
        let f = *b.get(i).unwrap_or(&0);
        i += 1;
        f & 1 != 0
    };
    if wide {
        let units = (0..n).filter_map(|k| u16_at(b, i + k * 2));
        char::decode_utf16(units).map(|c| c.unwrap_or('?')).collect()
    } else {
        b.get(i..(i + n).min(b.len())).unwrap_or(&[]).iter().map(|&c| cp1252(c)).collect()
    }
}

fn rk(v: u32) -> f64 {
    let x = if v & 2 != 0 { ((v as i32) >> 2) as f64 } else { f64::from_bits(((v & 0xFFFF_FFFC) as u64) << 32) };
    if v & 1 != 0 {
        x / 100.0
    } else {
        x
    }
}

struct Book {
    fonts: Vec<Font>,
    formats: HashMap<u16, String>,
    xfs: Vec<Xf>,
    palette: Vec<u32>,
    sst: Vec<String>,
    /// (nom, position du début de la feuille dans le flux)
    sheets: Vec<(String, usize)>,
    date1904: bool,
    biff5: bool,
}

impl Book {
    fn color(&self, icv: u16) -> Option<Rgb> {
        let v = match icv {
            0..=7 => PALETTE[icv as usize],
            8..=63 => *self.palette.get(icv as usize - 8)?,
            _ => return None,
        };
        Some(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }

    fn style(&self, ixfe: u16) -> XStyle {
        let xf = self.xfs.get(ixfe as usize).copied().unwrap_or_default();
        // Les polices sont numérotées sans le n° 4 (réservé dans le format)
        let fi = if xf.font >= 4 { xf.font as usize - 1 } else { xf.font as usize };
        let mut st = XStyle { size: 10.0, valign: VAlign::Bottom, ..Default::default() };
        if let Some(f) = self.fonts.get(fi) {
            st.size = f.size;
            st.bold = f.bold;
            st.italic = f.italic;
            st.underline = f.underline;
            st.strike = f.strike;
            st.font = f.kind;
            st.color = self.color(f.color).filter(|c| *c != Rgb::BLACK);
        }
        st.halign = match xf.halign {
            1 => Some(HAlign::Left),
            2 | 6 => Some(HAlign::Center),
            3 => Some(HAlign::Right),
            _ => None,
        };
        st.valign = match xf.valign {
            0 => VAlign::Top,
            1 => VAlign::Center,
            _ => VAlign::Bottom,
        };
        st.wrap = xf.wrap;
        if xf.pattern != 0 {
            st.fill = self.color(xf.fore);
        }
        for k in 0..4 {
            if xf.borders[k] != 0 {
                let width = match xf.borders[k] {
                    2 | 5 | 8 | 10 | 12 | 13 => 1.5,
                    _ => 0.75,
                };
                st.border[k] = Some(Border { width, color: self.color(xf.border_colors[k]).unwrap_or(Rgb::BLACK) });
            }
        }
        st.num_fmt = xf.fmt as u32;
        st
    }

    fn number(&self, v: f64, ixfe: u16) -> String {
        let fmt = self.xfs.get(ixfe as usize).map(|x| x.fmt).unwrap_or(0);
        let code = self.formats.get(&fmt).cloned().or_else(|| builtin_format(fmt as u32).map(String::from));
        let looks_date = code.as_deref().map_or(false, |c| {
            let l = c.to_lowercase();
            !l.contains("general") && (l.contains('y') || l.contains('d') || l.contains('h'))
        });
        let v = if self.date1904 && looks_date { v + 1462.0 } else { v };
        format_number(v, code.as_deref().filter(|c| !c.eq_ignore_ascii_case("general")))
    }
}

fn read_globals(recs: &[(u16, &[u8])]) -> Res<Book> {
    let mut b = Book {
        fonts: Vec::new(),
        formats: HashMap::new(),
        xfs: Vec::new(),
        palette: PALETTE.to_vec(),
        sst: Vec::new(),
        sheets: Vec::new(),
        date1904: false,
        biff5: false,
    };
    let mut k = 0;
    while k < recs.len() {
        let (t, d) = recs[k];
        match t {
            0x0809 => b.biff5 = u16_at(d, 0) == Some(0x0500),
            0x002F => return Err(t!("classeur protégé par un mot de passe").into()),
            0x0022 => b.date1904 = u16_at(d, 0) == Some(1),
            0x0031 => {
                let grbit = u16_at(d, 2).unwrap_or(0);
                let name = short_string(d, 14, false, b.biff5);
                b.fonts.push(Font {
                    size: u16_at(d, 0).unwrap_or(200) as f32 / 20.0,
                    italic: grbit & 0x02 != 0,
                    strike: grbit & 0x08 != 0,
                    color: u16_at(d, 4).unwrap_or(0x7FFF),
                    bold: u16_at(d, 6).unwrap_or(400) >= 600,
                    underline: d.get(10).copied().unwrap_or(0) != 0,
                    kind: classify_font(&name),
                });
            }
            0x041E => {
                let id = u16_at(d, 0).unwrap_or(0);
                let s = if b.biff5 { short_string(d, 2, false, true) } else { short_string(d, 2, true, false) };
                b.formats.insert(id, s);
            }
            0x00E0 => {
                let align = d.get(6).copied().unwrap_or(0);
                let bd = u32_at(d, 10).unwrap_or(0);
                let bd2 = u32_at(d, 14).unwrap_or(0);
                let fill = u16_at(d, 18).unwrap_or(0);
                b.xfs.push(Xf {
                    font: u16_at(d, 0).unwrap_or(0),
                    fmt: u16_at(d, 2).unwrap_or(0),
                    halign: align & 0x07,
                    wrap: align & 0x08 != 0,
                    valign: (align >> 4) & 0x07,
                    borders: [(bd & 0xF) as u8, ((bd >> 4) & 0xF) as u8, ((bd >> 8) & 0xF) as u8, ((bd >> 12) & 0xF) as u8],
                    border_colors: [((bd >> 16) & 0x7F) as u16, ((bd >> 23) & 0x7F) as u16, (bd2 & 0x7F) as u16, ((bd2 >> 7) & 0x7F) as u16],
                    pattern: ((bd2 >> 26) & 0x3F) as u8,
                    fore: fill & 0x7F,
                });
            }
            0x0092 => {
                let n = u16_at(d, 0).unwrap_or(0) as usize;
                for i in 0..n.min(56) {
                    if let Some(c) = d.get(2 + i * 4..2 + i * 4 + 3) {
                        b.palette[i] = (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32;
                    }
                }
            }
            0x0085 => {
                let pos = u32_at(d, 0).unwrap_or(0) as usize;
                let dt = d.get(5).copied().unwrap_or(0);
                if dt == 0 {
                    b.sheets.push((short_string(d, 6, false, b.biff5), pos));
                }
            }
            0x00FC => {
                // Table des chaînes partagées, et ses suites CONTINUE
                let mut segs = vec![&d[8.min(d.len())..]];
                while k + 1 < recs.len() && recs[k + 1].0 == 0x003C {
                    k += 1;
                    segs.push(recs[k].1);
                }
                let total = u32_at(d, 4).unwrap_or(0) as usize;
                let mut r = Reader { segs, seg: 0, pos: 0 };
                for _ in 0..total.min(2_000_000) {
                    match r.rich_string() {
                        Some(s) => b.sst.push(s),
                        None => break,
                    }
                }
            }
            0x000A => break,
            _ => {}
        }
        k += 1;
    }
    Ok(b)
}

/// Feuille `idx` d'un classeur .xls
pub fn parse_xls(data: &[u8], idx: usize) -> Res<SheetModel> {
    let cfb = Cfb::open(data)?;
    let stream = cfb.stream("Workbook").or_else(|| cfb.stream("Book")).ok_or(t!("ce fichier ne contient pas de classeur Excel"))?;
    let recs = records(&stream);
    let book = read_globals(&recs)?;
    let mut sh = SheetModel {
        names: book.sheets.iter().map(|s| s.0.clone()).collect(),
        current: idx.min(book.sheets.len().saturating_sub(1)),
        col_w: HashMap::new(),
        row_h: HashMap::new(),
        hidden_cols: Vec::new(),
        hidden_rows: Vec::new(),
        default_col_w: 8.43,
        default_row_h: 12.75,
        cells: Vec::new(),
        merges: Vec::new(),
        nrows: 0,
        ncols: 0,
        truncated: false,
    };
    let Some(&(_, start)) = book.sheets.get(sh.current) else {
        sh.names.push(t!("Feuille1").into());
        return Ok(sh);
    };
    let sheet = records(stream.get(start..).unwrap_or(&[]));

    let put = |sh: &mut SheetModel, r: usize, c: usize, text: String, kind: XKind, ixfe: u16| {
        if r >= MAX_ROWS || c >= MAX_COLS {
            if !text.is_empty() {
                sh.truncated = true;
            }
            return;
        }
        let st = book.style(ixfe);
        if text.is_empty() && st.fill.is_none() && st.border.iter().all(Option::is_none) {
            return;
        }
        sh.nrows = sh.nrows.max(r + 1);
        sh.ncols = sh.ncols.max(c + 1);
        sh.cells.push(XCell { r, c, text, kind, st });
    };
    // Formule dont le résultat est du texte : il suit dans l'enregistrement STRING
    let mut pending: Option<(usize, usize, u16)> = None;

    for (i, &(t, d)) in sheet.iter().enumerate() {
        let r = u16_at(d, 0).unwrap_or(0) as usize;
        let c = u16_at(d, 2).unwrap_or(0) as usize;
        let ixfe = u16_at(d, 4).unwrap_or(0);
        match t {
            0x000A if i > 0 => break,
            0x00FD => {
                let s = u32_at(d, 6).and_then(|k| book.sst.get(k as usize)).cloned().unwrap_or_default();
                put(&mut sh, r, c, s, XKind::Text, ixfe);
            }
            0x0204 => {
                let s = short_string(d, 6, true, book.biff5);
                put(&mut sh, r, c, s, XKind::Text, ixfe);
            }
            0x0203 => {
                let v = d.get(6..14).map(|b| f64::from_le_bytes(b.try_into().unwrap())).unwrap_or(0.0);
                put(&mut sh, r, c, book.number(v, ixfe), XKind::Number, ixfe);
            }
            0x027E => {
                let v = rk(u32_at(d, 6).unwrap_or(0));
                put(&mut sh, r, c, book.number(v, ixfe), XKind::Number, ixfe);
            }
            0x00BD => {
                let n = (d.len().saturating_sub(6)) / 6;
                for k in 0..n {
                    let x = u16_at(d, 4 + k * 6).unwrap_or(0);
                    let v = rk(u32_at(d, 6 + k * 6).unwrap_or(0));
                    put(&mut sh, r, c + k, book.number(v, x), XKind::Number, x);
                }
            }
            0x0201 => put(&mut sh, r, c, String::new(), XKind::Text, ixfe),
            0x00BE => {
                let n = (d.len().saturating_sub(6)) / 2;
                for k in 0..n {
                    put(&mut sh, r, c + k, String::new(), XKind::Text, u16_at(d, 4 + k * 2).unwrap_or(0));
                }
            }
            0x0205 => {
                let v = d.get(6).copied().unwrap_or(0);
                let text = if d.get(7) == Some(&1) {
                    t!("#ERREUR").to_string()
                } else if v != 0 {
                    t!("VRAI").to_string()
                } else {
                    t!("FAUX").to_string()
                };
                put(&mut sh, r, c, text, XKind::Other, ixfe);
            }
            0x0006 => {
                let res = d.get(6..14).unwrap_or(&[0; 8]);
                if res[6] == 0xFF && res[7] == 0xFF {
                    match res[0] {
                        0 => pending = Some((r, c, ixfe)),
                        1 => put(&mut sh, r, c, if res[2] != 0 { t!("VRAI").into() } else { t!("FAUX").into() }, XKind::Other, ixfe),
                        2 => put(&mut sh, r, c, t!("#ERREUR").into(), XKind::Other, ixfe),
                        _ => {}
                    }
                } else {
                    let v = f64::from_le_bytes(res.try_into().unwrap());
                    put(&mut sh, r, c, book.number(v, ixfe), XKind::Number, ixfe);
                }
            }
            0x0207 => {
                if let Some((r, c, x)) = pending.take() {
                    let mut segs = vec![d];
                    let mut j = i + 1;
                    while j < sheet.len() && sheet[j].0 == 0x003C {
                        segs.push(sheet[j].1);
                        j += 1;
                    }
                    let mut rd = Reader { segs, seg: 0, pos: 0 };
                    let s = if book.biff5 {
                        short_string(d, 0, true, true)
                    } else {
                        let n = rd.u16().unwrap_or(0) as usize;
                        let wide = rd.u8().unwrap_or(0) & 1 != 0;
                        rd.chars(n, wide).unwrap_or_default()
                    };
                    put(&mut sh, r, c, s, XKind::Text, x);
                }
            }
            0x00E5 => {
                let n = u16_at(d, 0).unwrap_or(0) as usize;
                for k in 0..n {
                    let o = 2 + k * 8;
                    let (r0, r1, c0, c1) = (u16_at(d, o), u16_at(d, o + 2), u16_at(d, o + 4), u16_at(d, o + 6));
                    if let (Some(r0), Some(r1), Some(c0), Some(c1)) = (r0, r1, c0, c1) {
                        if (r0 as usize) < MAX_ROWS && (c0 as usize) < MAX_COLS {
                            sh.merges.push([r0 as usize, c0 as usize, r1 as usize, c1 as usize]);
                        }
                    }
                }
            }
            0x007D => {
                let (first, last) = (u16_at(d, 0).unwrap_or(0) as usize, u16_at(d, 2).unwrap_or(0) as usize);
                let w = u16_at(d, 4).unwrap_or(2340) as f32 / 256.0;
                let hidden = u16_at(d, 8).unwrap_or(0) & 1 != 0;
                for col in first..=last.min(MAX_COLS) {
                    sh.col_w.insert(col, w);
                    if hidden {
                        sh.hidden_cols.push(col);
                    }
                }
            }
            0x0208 => {
                let h = u16_at(d, 6).unwrap_or(255);
                let flags = u16_at(d, 12).unwrap_or(0);
                if r < MAX_ROWS {
                    if flags & 0x40 != 0 {
                        sh.row_h.insert(r, (h & 0x7FFF) as f32 / 20.0);
                    }
                    if flags & 0x20 != 0 {
                        sh.hidden_rows.push(r);
                    }
                }
            }
            0x0055 => sh.default_col_w = u16_at(d, 0).unwrap_or(8) as f32 + 0.43,
            0x0225 => sh.default_row_h = u16_at(d, 2).unwrap_or(255) as f32 / 20.0,
            _ => {}
        }
    }
    for m in &sh.merges {
        sh.nrows = sh.nrows.max((m[2] + 1).min(MAX_ROWS));
        sh.ncols = sh.ncols.max((m[3] + 1).min(MAX_COLS));
    }
    Ok(sh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texte_word_tableaux_champs() {
        let s = "Titre\rAvant\u{13} PAGE \u{14}3\u{15} après\rA1\u{07}B1\u{07}\u{07}A2\rsuite\u{07}B2\u{07}\u{07}Fin\u{0C}Page 2\r";
        let chars: Vec<char> = s.chars().collect();
        // Propriétés comme Word les enregistre : paragraphes des cellules « dans un
        // tableau », marques de fin de ligne « ttp »
        let table_start = s.find("A1").unwrap();
        let table_end = s.find("Fin").unwrap();
        let byte = |i: usize| s.char_indices().nth(i).map(|(b, _)| b).unwrap_or(0);
        let props = |i: usize| -> Option<PInfo> {
            let b = byte(i);
            let in_table = b >= table_start && b < table_end;
            let row_end = in_table && chars[i] == '\u{07}' && i > 0 && chars[i - 1] == '\u{07}';
            Some(PInfo { in_table, row_end, heading: (i == 5).then_some(1), ..PInfo::default() })
        };
        let d = doc_model(&chars, &props);
        let kinds: Vec<String> = d
            .blocks
            .iter()
            .map(|b| match b {
                Block::Para(p) => p.plain(),
                Block::Table(r) => format!("T{}x{}", r.len(), r[0].len()),
                Block::PageBreak => "|".into(),
            })
            .collect();
        assert_eq!(kinds, ["Titre", "Avant3 après", "T2x2", "Fin", "|", "Page 2"]);
        let Block::Table(rows) = &d.blocks[2] else { panic!() };
        assert_eq!(rows[1][0].paras.len(), 2);
        assert_eq!(rows[1][0].paras[1].plain(), "suite");
        let Block::Para(t) = &d.blocks[0] else { panic!() };
        assert_eq!(t.heading, Some(1));
        // Sans propriétés : la règle de secours garde les tableaux
        let d = doc_model(&chars, &|_| None);
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Table(_))));
    }

    /// Fichiers enregistrés par LibreOffice aux formats Word 97 et Excel 97
    #[test]
    fn vrais_fichiers() {
        let d = parse_doc(include_bytes!("../tests/fixtures/cours.doc")).unwrap();
        let texts: Vec<String> = d
            .blocks
            .iter()
            .map(|b| match b {
                Block::Para(p) => p.plain(),
                Block::Table(r) => format!("T{}x{}", r.len(), r[0].len()),
                Block::PageBreak => "|".into(),
            })
            .collect();
        assert_eq!(texts[0], "Planification du module 117");
        assert!(texts.contains(&"T2x2".to_string()));
        assert!(texts.contains(&"Test le 12.03.2026 – prix 50 €".to_string()));
        assert!(texts.contains(&"|".to_string()));
        let Block::Para(h) = &d.blocks[0] else { panic!() };
        assert_eq!(h.heading, Some(1));

        let x = include_bytes!("../tests/fixtures/classeur.xls");
        let s = parse_xls(x, 0).unwrap();
        assert_eq!(s.names, ["Notes 1A", "Résumé"]);
        let cell = |r, c| s.cells.iter().find(|x| x.r == r && x.c == c).map(|x| x.text.clone()).unwrap_or_default();
        assert_eq!(cell(0, 0), "Élève");
        assert_eq!(cell(1, 2), "12.03.2026");
        assert_eq!(cell(1, 3), "85%");
        assert_eq!(cell(1, 4), "1'234'567.89");
        assert_eq!(cell(3, 0), "Moyenne");
        assert_eq!(cell(3, 1), "4.875");
        assert_eq!(s.merges, vec![[5, 0, 5, 2]]);
        assert!(s.cells[0].st.bold && s.cells[0].st.fill == Some(Rgb(31, 78, 121)));
        assert_eq!(parse_xls(x, 1).unwrap().cells[1].text, "VRAI");
        assert!(parse_doc(b"pas un document").is_err());
    }

    #[test]
    fn nombres_rk_et_windows_1252() {
        assert_eq!(rk((5 << 2) | 2), 5.0);
        assert_eq!(rk((1234 << 2) | 3), 12.34);
        assert_eq!(cp1252(0x80), '€');
        assert_eq!(cp1252(0xE9), 'é');
        // Chaîne coupée entre deux enregistrements, avec changement de largeur
        let a: &[u8] = &[4, 0, 0, b'a', b'b'];
        let b: &[u8] = &[1, 0xE9, 0x00, 0x20, 0x00];
        let mut r = Reader { segs: vec![a, b], seg: 0, pos: 0 };
        assert_eq!(r.rich_string().unwrap(), "abé ");
    }
}
