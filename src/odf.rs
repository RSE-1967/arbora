//! Analyse des documents LibreOffice (OpenDocument) : textes .odt, classeurs .ods et
//! présentations .odp. Le XML est converti dans les mêmes modèles que Word et Excel
//! (`DocModel`, `SheetModel`), puis dessiné par les mêmes fonctions (`office.rs`).
//!
//! Comme `office_parse`, ce module ne dépend d'aucune crate : il est testé seul.
//!
//! Rappel du format : un fichier OpenDocument est une archive ZIP. `content.xml` contient
//! le texte et les styles « automatiques » (P1, T1, ce1…), `styles.xml` les styles
//! nommés (Standard, Heading 1…), le format de page et les styles par défaut.

use std::collections::HashMap;

use crate::office_parse::{
    attr, classify_font, decode_entities, tokenize, Block, Border, Cell, DocModel, FontKind, HAlign, Para, RFmt, Rgb, Run,
    SheetModel, Tok, VAlign, XCell, XKind, XStyle, MAX_COLS, MAX_ROWS,
};

const MAX_BLOCKS: usize = 600;

/// "2.5cm", "12pt", "0.5in", "3mm" → points
pub fn length_pt(v: &str) -> Option<f32> {
    let v = v.trim();
    let i = v.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(v.len());
    let n: f32 = v[..i].trim().parse().ok()?;
    Some(match &v[i..] {
        "pt" | "" => n,
        "cm" => n * 28.346_457,
        "mm" => n * 2.834_645_7,
        "in" => n * 72.0,
        "pc" => n * 12.0,
        "px" => n * 0.75,
        _ => return None,
    })
}

fn color(v: &str) -> Option<Rgb> {
    if v == "transparent" {
        None
    } else {
        Rgb::from_hex(v)
    }
}

// ===========================================================================
// Styles
// ===========================================================================

#[derive(Clone, Debug, Default)]
struct TextProps {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    size: Option<f32>,
    /// Taille relative au style parent (« 130% »)
    size_pct: Option<f32>,
    color: Option<Rgb>,
    highlight: Option<Rgb>,
    font: Option<FontKind>,
    caps: Option<bool>,
    vert: Option<i8>,
}

impl TextProps {
    fn merge(&mut self, o: &TextProps) {
        macro_rules! m {
            ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f; } )* };
        }
        m!(bold, italic, underline, strike, color, highlight, font, caps, vert);
        if let Some(p) = o.size_pct {
            self.size = Some(self.size.unwrap_or(12.0) * p / 100.0);
        } else if o.size.is_some() {
            self.size = o.size;
        }
    }

    fn rfmt(&self) -> RFmt {
        RFmt {
            bold: self.bold.unwrap_or(false),
            italic: self.italic.unwrap_or(false),
            underline: self.underline.unwrap_or(false),
            strike: self.strike.unwrap_or(false),
            size: self.size.unwrap_or(12.0),
            color: self.color.unwrap_or(Rgb::BLACK),
            highlight: self.highlight,
            font: self.font.unwrap_or_default(),
            vert: self.vert.unwrap_or(0),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct ParaProps {
    align: Option<HAlign>,
    before: Option<f32>,
    after: Option<f32>,
    indent: Option<f32>,
    first: Option<f32>,
    line: Option<f32>,
    break_before: Option<bool>,
}

impl ParaProps {
    fn merge(&mut self, o: &ParaProps) {
        macro_rules! m {
            ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f; } )* };
        }
        m!(align, before, after, indent, first, line, break_before);
    }
}

#[derive(Clone, Debug, Default)]
struct CellProps {
    fill: Option<Rgb>,
    /// gauche, droite, haut, bas
    border: [Option<Option<Border>>; 4],
    valign: Option<VAlign>,
    wrap: Option<bool>,
}

impl CellProps {
    fn merge(&mut self, o: &CellProps) {
        if o.fill.is_some() {
            self.fill = o.fill;
        }
        for i in 0..4 {
            if o.border[i].is_some() {
                self.border[i] = o.border[i];
            }
        }
        if o.valign.is_some() {
            self.valign = o.valign;
        }
        if o.wrap.is_some() {
            self.wrap = o.wrap;
        }
    }
}

#[derive(Clone, Debug, Default)]
struct OStyle {
    parent: Option<String>,
    list_style: Option<String>,
    text: TextProps,
    para: ParaProps,
    cell: CellProps,
    /// Largeur de colonne, hauteur de ligne (points)
    col_w: Option<f32>,
    row_h: Option<f32>,
}

/// Niveau d'une liste : puce, ou numérotation avec préfixe et suffixe
#[derive(Clone, Debug)]
enum ListLevel {
    Bullet(String),
    Number { format: String, prefix: String, suffix: String, start: u32 },
}

#[derive(Clone, Copy, Debug)]
struct PageLayout {
    w: f32,
    h: f32,
    ml: f32,
    mr: f32,
    mt: f32,
}

#[derive(Default)]
struct Styles {
    /// "famille/nom" → style ; "famille/" pour le style par défaut de la famille
    map: HashMap<String, OStyle>,
    fonts: HashMap<String, FontKind>,
    lists: HashMap<String, Vec<ListLevel>>,
    layouts: HashMap<String, PageLayout>,
    master_layout: Option<String>,
}

fn read_text_props(a: &str, t: &mut TextProps, fonts: &HashMap<String, FontKind>) {
    if let Some(v) = attr(a, "fo:font-weight") {
        t.bold = Some(v == "bold" || v.parse::<u32>().map_or(false, |w| w >= 600));
    }
    if let Some(v) = attr(a, "fo:font-style") {
        t.italic = Some(v == "italic" || v == "oblique");
    }
    if let Some(v) = attr(a, "style:text-underline-style") {
        t.underline = Some(v != "none");
    }
    if let Some(v) = attr(a, "style:text-line-through-style") {
        t.strike = Some(v != "none");
    }
    if let Some(v) = attr(a, "fo:font-size") {
        if let Some(p) = v.strip_suffix('%') {
            t.size_pct = p.trim().parse().ok();
        } else {
            t.size = length_pt(v);
        }
    }
    if let Some(c) = attr(a, "fo:color").and_then(color) {
        t.color = Some(c);
    }
    if let Some(c) = attr(a, "fo:background-color") {
        t.highlight = color(c);
    }
    if let Some(f) = attr(a, "style:font-name") {
        t.font = Some(fonts.get(f).copied().unwrap_or_else(|| classify_font(f)));
    } else if let Some(f) = attr(a, "fo:font-family") {
        t.font = Some(classify_font(f.trim_matches('\'')));
    }
    if let Some(v) = attr(a, "fo:text-transform") {
        t.caps = Some(v == "uppercase");
    }
    if let Some(v) = attr(a, "style:text-position") {
        let first = v.split_whitespace().next().unwrap_or("0");
        t.vert = Some(if first == "super" {
            1
        } else if first == "sub" {
            -1
        } else {
            match first.trim_end_matches('%').parse::<f32>() {
                Ok(x) if x > 0.0 => 1,
                Ok(x) if x < 0.0 => -1,
                _ => 0,
            }
        });
    }
}

fn read_para_props(a: &str, p: &mut ParaProps) {
    if let Some(v) = attr(a, "fo:text-align") {
        p.align = Some(match v {
            "center" => HAlign::Center,
            "end" | "right" => HAlign::Right,
            _ => HAlign::Left,
        });
    }
    let len = |n: &str| attr(a, n).and_then(length_pt);
    if let Some(v) = len("fo:margin-top") {
        p.before = Some(v);
    }
    if let Some(v) = len("fo:margin-bottom") {
        p.after = Some(v);
    }
    if let Some(v) = len("fo:margin-left") {
        p.indent = Some(v);
    }
    if let Some(v) = len("fo:text-indent") {
        p.first = Some(v);
    }
    if let Some(v) = attr(a, "fo:line-height") {
        if let Some(pct) = v.strip_suffix('%') {
            p.line = pct.trim().parse::<f32>().ok().map(|x| x / 100.0);
        } else if v == "normal" {
            p.line = Some(1.0);
        }
    }
    if let Some(v) = attr(a, "fo:break-before") {
        p.break_before = Some(v == "page");
    }
}

/// "0.06pt solid #000000" → bordure ; "none" → aucune
fn border(v: &str) -> Option<Border> {
    if v == "none" || v.is_empty() {
        return None;
    }
    let mut width = 0.75;
    let mut c = Rgb::BLACK;
    for part in v.split_whitespace() {
        if part.starts_with('#') {
            c = Rgb::from_hex(part).unwrap_or(Rgb::BLACK);
        } else if let Some(w) = length_pt(part) {
            width = w;
        }
    }
    Some(Border { width: width.clamp(0.75, 3.0), color: c })
}

fn read_cell_props(a: &str, c: &mut CellProps) {
    if let Some(v) = attr(a, "fo:background-color") {
        c.fill = color(v);
    }
    if let Some(v) = attr(a, "fo:border") {
        c.border = [Some(border(v)); 4];
    }
    for (i, n) in ["fo:border-left", "fo:border-right", "fo:border-top", "fo:border-bottom"].iter().enumerate() {
        if let Some(v) = attr(a, n) {
            c.border[i] = Some(border(v));
        }
    }
    if let Some(v) = attr(a, "style:vertical-align") {
        c.valign = Some(match v {
            "top" => VAlign::Top,
            "middle" => VAlign::Center,
            _ => VAlign::Bottom,
        });
    }
    if let Some(v) = attr(a, "fo:wrap-option") {
        c.wrap = Some(v == "wrap");
    }
}

impl Styles {
    /// Lit les styles d'un fichier (styles.xml puis content.xml)
    fn parse(&mut self, xml: &str) {
        let mut cur: Option<(String, OStyle)> = None;
        let mut list: Option<(String, Vec<ListLevel>)> = None;
        let mut layout: Option<String> = None;
        for t in tokenize(xml) {
            match t {
                Tok::Open { name, attrs: a, empty } => match name {
                    "style:font-face" => {
                        if let Some(n) = attr(a, "style:name") {
                            let kind = match attr(a, "style:font-family-generic") {
                                Some("roman") => FontKind::Serif,
                                Some("modern") => FontKind::Mono,
                                Some("swiss") => FontKind::Sans,
                                _ => classify_font(attr(a, "svg:font-family").unwrap_or(n).trim_matches('\'')),
                            };
                            self.fonts.insert(n.to_string(), kind);
                        }
                    }
                    "style:style" | "style:default-style" => {
                        let fam = attr(a, "style:family").unwrap_or("");
                        let key = match name {
                            "style:default-style" => format!("{fam}/"),
                            _ => format!("{fam}/{}", attr(a, "style:name").unwrap_or("")),
                        };
                        let s = OStyle {
                            parent: attr(a, "style:parent-style-name").map(|p| format!("{fam}/{p}")),
                            list_style: attr(a, "style:list-style-name").map(String::from),
                            ..Default::default()
                        };
                        if empty {
                            self.map.insert(key, s);
                        } else {
                            cur = Some((key, s));
                        }
                    }
                    // Les propriétés d'un niveau de liste (taille de la puce…) ne
                    // concernent pas le style qui contient la liste
                    "style:text-properties" if list.is_none() => {
                        if let Some((_, s)) = &mut cur {
                            read_text_props(a, &mut s.text, &self.fonts);
                        }
                    }
                    "style:paragraph-properties" if list.is_none() => {
                        if let Some((_, s)) = &mut cur {
                            read_para_props(a, &mut s.para);
                        }
                    }
                    "style:table-cell-properties" => {
                        if let Some((_, s)) = &mut cur {
                            read_cell_props(a, &mut s.cell);
                        }
                    }
                    "style:table-column-properties" => {
                        if let Some((_, s)) = &mut cur {
                            s.col_w = attr(a, "style:column-width").and_then(length_pt);
                        }
                    }
                    "style:table-row-properties" => {
                        if let Some((_, s)) = &mut cur {
                            s.row_h = attr(a, "style:row-height").and_then(length_pt);
                        }
                    }
                    "text:list-style" => {
                        list = Some((attr(a, "style:name").unwrap_or("").to_string(), Vec::new()));
                    }
                    "text:list-level-style-bullet" | "text:list-level-style-number" | "text:list-level-style-image" => {
                        if let Some((_, levels)) = &mut list {
                            let lvl = attr(a, "text:level").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
                            let item = if name == "text:list-level-style-number" {
                                ListLevel::Number {
                                    format: attr(a, "style:num-format").unwrap_or("1").to_string(),
                                    prefix: decode_entities(attr(a, "style:num-prefix").unwrap_or("")),
                                    suffix: decode_entities(attr(a, "style:num-suffix").unwrap_or("")),
                                    start: attr(a, "text:start-value").and_then(|v| v.parse().ok()).unwrap_or(1),
                                }
                            } else {
                                let c = attr(a, "text:bullet-char").map(decode_entities).unwrap_or_else(|| "•".into());
                                // Puces de polices symboles (Wingdings…) : puce simple
                                let c = if c.chars().all(|ch| ('\u{E000}'..='\u{F8FF}').contains(&ch)) { "•".into() } else { c };
                                ListLevel::Bullet(c)
                            };
                            while levels.len() < lvl {
                                levels.push(ListLevel::Bullet("•".into()));
                            }
                            levels[lvl - 1] = item;
                        }
                    }
                    "style:page-layout" => layout = attr(a, "style:name").map(String::from),
                    "style:page-layout-properties" => {
                        let len = |n: &str| attr(a, n).and_then(length_pt);
                        if let Some(l) = &layout {
                            let pl = PageLayout {
                                w: len("fo:page-width").unwrap_or(595.0),
                                h: len("fo:page-height").unwrap_or(842.0),
                                ml: len("fo:margin-left").unwrap_or(56.7),
                                mr: len("fo:margin-right").unwrap_or(56.7),
                                mt: len("fo:margin-top").unwrap_or(56.7),
                            };
                            self.layouts.insert(l.clone(), pl);
                        }
                    }
                    "style:master-page" => {
                        if self.master_layout.is_none() {
                            self.master_layout = attr(a, "style:page-layout-name").map(String::from);
                        }
                    }
                    _ => {}
                },
                Tok::Close(n) => match n {
                    "style:style" | "style:default-style" => {
                        if let Some((k, s)) = cur.take() {
                            self.map.insert(k, s);
                        }
                    }
                    "text:list-style" => {
                        if let Some((k, v)) = list.take() {
                            self.lists.insert(k, v);
                        }
                    }
                    _ => {}
                },
                Tok::Text(_) => {}
            }
        }
    }

    /// Chaîne d'héritage d'un style, du plus général au plus précis
    fn chain(&self, key: &str) -> Vec<&OStyle> {
        let mut v = Vec::new();
        let mut k = Some(key.to_string());
        while let Some(cur) = k {
            let Some(s) = self.map.get(&cur) else { break };
            v.push(s);
            if v.len() > 12 {
                break;
            }
            k = s.parent.clone();
        }
        if let Some(fam) = key.split('/').next() {
            if let Some(d) = self.map.get(&format!("{fam}/")) {
                v.push(d);
            }
        }
        v.reverse();
        v
    }

    fn text(&self, family: &str, name: Option<&str>, base: &mut TextProps) {
        let Some(n) = name else { return };
        for s in self.chain(&format!("{family}/{n}")) {
            base.merge(&s.text);
        }
    }

    fn para(&self, name: Option<&str>) -> (ParaProps, TextProps, Option<String>) {
        let mut p = ParaProps::default();
        let mut t = TextProps::default();
        let mut list = None;
        let key = format!("paragraph/{}", name.unwrap_or(""));
        for s in self.chain(&key) {
            p.merge(&s.para);
            t.merge(&s.text);
            if s.list_style.is_some() {
                list = s.list_style.clone();
            }
        }
        (p, t, list)
    }

    fn cell(&self, name: Option<&str>) -> (CellProps, TextProps, ParaProps) {
        let (mut c, mut t, mut p) = (CellProps::default(), TextProps::default(), ParaProps::default());
        for s in self.chain(&format!("table-cell/{}", name.unwrap_or("Default"))) {
            c.merge(&s.cell);
            t.merge(&s.text);
            p.merge(&s.para);
        }
        (c, t, p)
    }

    fn page(&self) -> PageLayout {
        self.master_layout
            .as_ref()
            .and_then(|l| self.layouts.get(l))
            .or_else(|| self.layouts.values().next())
            .copied()
            .unwrap_or(PageLayout { w: 595.0, h: 842.0, ml: 56.7, mr: 56.7, mt: 56.7 })
    }
}

fn counter(v: u32, format: &str) -> String {
    match format {
        "a" | "A" => {
            let mut n = v.max(1);
            let mut s = Vec::new();
            while n > 0 {
                n -= 1;
                s.push((b'a' + (n % 26) as u8) as char);
                n /= 26;
            }
            let s: String = s.into_iter().rev().collect();
            if format == "A" {
                s.to_uppercase()
            } else {
                s
            }
        }
        "i" | "I" => {
            let mut n = v;
            let mut s = String::new();
            for (val, r) in [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
                while n >= val {
                    s.push_str(r);
                    n -= val;
                }
            }
            if format == "I" {
                s.to_uppercase()
            } else {
                s
            }
        }
        "" => String::new(),
        _ => v.to_string(),
    }
}

// ===========================================================================
// Textes (.odt) et présentations (.odp)
// ===========================================================================

struct ParaB {
    style: Option<String>,
    heading: Option<u8>,
    /// (styles des éléments text:span englobants, texte)
    runs: Vec<(Vec<String>, String)>,
    images: Vec<(usize, Run)>,
    /// Étiquette de liste (puce ou numéro) et niveau
    label: Option<(String, usize)>,
}

struct ListCtx {
    style: Option<String>,
    /// Le prochain paragraphe de l'élément reçoit l'étiquette
    pending: bool,
}

/// Convertit le XML d'un texte ou d'une présentation en `DocModel`.
/// `presentation` : chaque diapositive commence une nouvelle page, et le texte des
/// cadres est lu (dans un texte, les zones de texte flottantes sont ignorées).
pub fn parse_doc(content: &str, styles_xml: &str, presentation: bool) -> DocModel {
    let mut st = Styles::default();
    st.parse(styles_xml);
    st.parse(content);
    let pg = st.page();
    let margin = |m: f32| if presentation && m < 10.0 { 28.0 } else { m };
    let mut doc = DocModel {
        blocks: Vec::new(),
        page_w: pg.w,
        page_h: pg.h,
        margin_l: margin(pg.ml),
        margin_r: margin(pg.mr),
        margin_t: margin(pg.mt),
        truncated: false,
    };

    let mut in_body = false;
    let mut skip: Option<(&str, usize)> = None;
    let mut para: Option<ParaB> = None;
    let mut spans: Vec<String> = Vec::new();
    let mut lists: Vec<ListCtx> = Vec::new();
    let mut counters = [0u32; 10];
    // Tableaux en cours : lignes, puis cellule ouverte
    let mut tables: Vec<(Vec<Vec<Cell>>, Option<Cell>)> = Vec::new();
    let mut frame: Option<(f32, f32)> = None;
    // Style de texte du cadre courant (présentations : taille des titres et du texte)
    let mut frame_text: Option<TextProps> = None;
    let mut slides = 0usize;

    let finish = |pb: ParaB, st: &Styles, frame_text: &Option<TextProps>| -> (Para, bool) {
        let (pp, mut base, _) = st.para(pb.style.as_deref());
        if let Some(ft) = frame_text {
            let mut b = ft.clone();
            b.merge(&base);
            base = b;
        }
        if let Some(l) = pb.heading {
            if base.size.is_none() {
                base.size = Some(match l {
                    1 => 18.0,
                    2 => 15.0,
                    _ => 13.0,
                });
                base.bold.get_or_insert(true);
            }
        }
        let mut runs: Vec<Run> = Vec::new();
        let mut indent = pp.indent;
        if let Some((lbl, lvl)) = &pb.label {
            runs.push(Run::Text { text: format!("{lbl}  "), f: base.rfmt() });
            if indent.unwrap_or(0.0) < 1.0 {
                indent = Some(18.0 * (*lvl as f32 + 1.0));
            }
        }
        let mut img_iter = pb.images.into_iter().peekable();
        for (i, (span_styles, text)) in pb.runs.into_iter().enumerate() {
            while img_iter.peek().map_or(false, |(at, _)| *at <= i) {
                runs.push(img_iter.next().unwrap().1);
            }
            let mut f = base.clone();
            for s in &span_styles {
                st.text("text", Some(s), &mut f);
            }
            let text = if f.caps == Some(true) { text.to_uppercase() } else { text };
            let rf = f.rfmt();
            if let Some(Run::Text { text: t, f: lf }) = runs.last_mut() {
                if *lf == rf {
                    t.push_str(&text);
                    continue;
                }
            }
            runs.push(Run::Text { text, f: rf });
        }
        runs.extend(img_iter.map(|(_, r)| r));
        let p = Para {
            runs,
            align: pp.align.unwrap_or_default(),
            before: pp.before.unwrap_or(0.0),
            after: pp.after.unwrap_or(0.0),
            indent: indent.unwrap_or(0.0),
            first: pp.first.unwrap_or(0.0),
            line: pp.line.unwrap_or(1.0),
            base_size: base.size.unwrap_or(12.0),
            heading: pb.heading,
        };
        (p, pp.break_before == Some(true))
    };

    let toks = tokenize(content);
    for t in toks {
        if doc.blocks.len() >= MAX_BLOCKS {
            doc.truncated = true;
            break;
        }
        // Éléments ignorés avec tout leur contenu
        if let Some((n, depth)) = &mut skip {
            match t {
                Tok::Open { name, empty: false, .. } if name == *n => *depth += 1,
                Tok::Close(name) if name == *n => {
                    *depth -= 1;
                    if *depth == 0 {
                        skip = None;
                    }
                }
                _ => {}
            }
            continue;
        }
        match t {
            Tok::Open { name, attrs: a, empty } => {
                if !in_body {
                    in_body = name == "office:text" || name == "office:presentation";
                    continue;
                }
                let ignored = matches!(
                    name,
                    "office:annotation"
                        | "text:note-body"
                        | "text:tracked-changes"
                        | "presentation:notes"
                        | "text:sequence-decls"
                        | "office:forms"
                        | "table:table-columns"
                ) || (name.starts_with("draw:")
                    && !matches!(name, "draw:frame" | "draw:image" | "draw:page")
                    && !(presentation && name == "draw:text-box"));
                if ignored {
                    if !empty {
                        skip = Some((name, 1));
                    }
                    continue;
                }
                match name {
                    "draw:page" => {
                        if slides > 0 {
                            doc.blocks.push(Block::PageBreak);
                        }
                        slides += 1;
                    }
                    "text:p" | "text:h" => {
                        let heading = (name == "text:h")
                            .then(|| attr(a, "text:outline-level").and_then(|v| v.parse::<u8>().ok()).unwrap_or(1));
                        let mut label = None;
                        if let Some(l) = lists.last_mut() {
                            if l.pending {
                                l.pending = false;
                                let lvl = lists.len() - 1;
                                let style = lists.iter().find_map(|l| l.style.clone()).or_else(|| st.para(attr(a, "text:style-name")).2);
                                let level = style.as_ref().and_then(|s| st.lists.get(s)).and_then(|v| v.get(lvl).cloned());
                                let txt = match level {
                                    Some(ListLevel::Number { format, prefix, suffix, start }) => {
                                        let n = counters[lvl.min(9)] + start - 1;
                                        format!("{prefix}{}{suffix}", counter(n, &format))
                                    }
                                    Some(ListLevel::Bullet(b)) => b,
                                    None => "•".into(),
                                };
                                label = Some((txt, lvl));
                            }
                        }
                        let pb = ParaB {
                            style: attr(a, "text:style-name").map(String::from),
                            heading,
                            runs: Vec::new(),
                            images: Vec::new(),
                            label,
                        };
                        spans.clear();
                        if empty {
                            let (p, brk) = finish(pb, &st, &frame_text);
                            push_para(&mut doc, &mut tables, p, brk);
                        } else {
                            para = Some(pb);
                        }
                    }
                    "text:span" | "text:a" => {
                        if !empty {
                            spans.push(attr(a, "text:style-name").unwrap_or("").to_string());
                        }
                    }
                    "text:s" => {
                        if let Some(p) = &mut para {
                            let n = attr(a, "text:c").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(200);
                            p.runs.push((spans.clone(), " ".repeat(n)));
                        }
                    }
                    "text:tab" => {
                        if let Some(p) = &mut para {
                            p.runs.push((spans.clone(), "    ".into()));
                        }
                    }
                    "text:line-break" => {
                        if let Some(p) = &mut para {
                            p.runs.push((spans.clone(), "\n".into()));
                        }
                    }
                    "text:list" => {
                        if lists.is_empty() && attr(a, "text:continue-numbering") != Some("true") {
                            counters = [0; 10];
                        }
                        lists.push(ListCtx { style: attr(a, "text:style-name").map(String::from), pending: false });
                    }
                    "text:list-item" => {
                        let lvl = lists.len().saturating_sub(1).min(9);
                        counters[lvl] += 1;
                        for c in counters.iter_mut().skip(lvl + 1) {
                            *c = 0;
                        }
                        if let Some(l) = lists.last_mut() {
                            l.pending = true;
                        }
                    }
                    "table:table" => tables.push((Vec::new(), None)),
                    "table:table-row" => {
                        if let Some((rows, _)) = tables.last_mut() {
                            rows.push(Vec::new());
                        }
                    }
                    "table:table-cell" => {
                        if let Some((_, cell)) = tables.last_mut() {
                            let (cp, _, _) = st.cell(attr(a, "table:style-name"));
                            let span = attr(a, "table:number-columns-spanned").and_then(|v| v.parse().ok()).unwrap_or(1);
                            let c = Cell { paras: Vec::new(), span, fill: cp.fill };
                            if empty {
                                if let Some((rows, _)) = tables.last_mut() {
                                    if let Some(r) = rows.last_mut() {
                                        r.push(c);
                                    }
                                }
                            } else {
                                *cell = Some(c);
                            }
                        }
                    }
                    "draw:frame" => {
                        let w = attr(a, "svg:width").and_then(length_pt).unwrap_or(0.0);
                        let h = attr(a, "svg:height").and_then(length_pt).unwrap_or(0.0);
                        frame = Some((w, h));
                        if presentation {
                            let mut ft = TextProps::default();
                            st.text("presentation", attr(a, "presentation:style-name"), &mut ft);
                            st.text("graphic", attr(a, "draw:style-name"), &mut ft);
                            ft.merge(&st.para(attr(a, "draw:text-style-name")).1);
                            if attr(a, "presentation:class") == Some("title") && ft.size.is_none() {
                                ft.size = Some(32.0);
                            }
                            frame_text = Some(ft);
                        }
                    }
                    "draw:image" => {
                        let href = attr(a, "xlink:href").unwrap_or("").trim_start_matches("./").to_string();
                        let (w, h) = frame.unwrap_or((200.0, 150.0));
                        if !href.is_empty() && !href.contains("://") {
                            let img = Run::Image { rid: href, w, h };
                            match &mut para {
                                Some(p) => {
                                    let at = p.runs.len();
                                    p.images.push((at, img));
                                }
                                None => {
                                    let p = Para {
                                        runs: vec![img],
                                        align: HAlign::Center,
                                        before: 4.0,
                                        after: 4.0,
                                        indent: 0.0,
                                        first: 0.0,
                                        line: 1.0,
                                        base_size: 12.0,
                                        heading: None,
                                    };
                                    push_para(&mut doc, &mut tables, p, false);
                                }
                            }
                        }
                        if !empty {
                            // Contenu de draw:image (texte de remplacement) ignoré
                            skip = Some(("draw:image", 1));
                        }
                    }
                    _ => {}
                }
            }
            Tok::Close(name) => match name {
                "text:p" | "text:h" => {
                    if let Some(pb) = para.take() {
                        let (p, brk) = finish(pb, &st, &frame_text);
                        push_para(&mut doc, &mut tables, p, brk);
                    }
                    spans.clear();
                }
                "text:span" | "text:a" => {
                    spans.pop();
                }
                "text:list" => {
                    lists.pop();
                }
                "table:table-cell" => {
                    if let Some((rows, cell)) = tables.last_mut() {
                        if let (Some(c), Some(r)) = (cell.take(), rows.last_mut()) {
                            r.push(c);
                        }
                    }
                }
                "table:table" => {
                    if let Some((rows, _)) = tables.pop() {
                        let rows: Vec<Vec<Cell>> = rows.into_iter().filter(|r| !r.is_empty()).collect();
                        match tables.last_mut() {
                            // Tableau dans un tableau : son texte va dans la cellule
                            Some((_, Some(outer))) => {
                                for c in rows.into_iter().flatten() {
                                    outer.paras.extend(c.paras);
                                }
                            }
                            _ if !rows.is_empty() => doc.blocks.push(Block::Table(rows)),
                            _ => {}
                        }
                    }
                }
                "draw:frame" => {
                    frame = None;
                    frame_text = None;
                }
                "office:text" | "office:presentation" => in_body = false,
                _ => {}
            },
            Tok::Text(s) => {
                if let Some(p) = &mut para {
                    p.runs.push((spans.clone(), decode_entities(s)));
                }
            }
        }
    }
    doc
}

fn push_para(doc: &mut DocModel, tables: &mut [(Vec<Vec<Cell>>, Option<Cell>)], p: Para, page_break: bool) {
    if let Some((_, Some(cell))) = tables.last_mut() {
        cell.paras.push(p);
        return;
    }
    if page_break && !doc.blocks.is_empty() {
        doc.blocks.push(Block::PageBreak);
    }
    doc.blocks.push(Block::Para(p));
}

// ===========================================================================
// Classeurs (.ods)
// ===========================================================================

/// Largeur en points → unité des largeurs de colonnes Excel (`SheetModel::col_w`)
fn col_units(pt: f32) -> f32 {
    ((pt / 0.75 - 5.0) / 7.0).max(0.5)
}

/// Lit la feuille `sheet_idx` d'un classeur. Le texte des cellules est celui affiché
/// par LibreOffice (déjà mis en forme : 1'234.50, 12.03.2025…).
pub fn parse_sheet(content: &str, styles_xml: &str, sheet_idx: usize) -> SheetModel {
    let mut st = Styles::default();
    st.parse(styles_xml);
    st.parse(content);
    let mut sh = SheetModel {
        names: Vec::new(),
        current: 0,
        col_w: HashMap::new(),
        row_h: HashMap::new(),
        hidden_cols: Vec::new(),
        hidden_rows: Vec::new(),
        default_col_w: col_units(64.0),
        default_row_h: 12.8,
        cells: Vec::new(),
        merges: Vec::new(),
        nrows: 0,
        ncols: 0,
        truncated: false,
    };

    let mut table = -1i64;
    let mut active = false;
    let (mut row, mut col) = (0usize, 0usize);
    let mut row_rep = 1usize;
    let mut row_cells: Vec<XCell> = Vec::new();
    let mut col_default: Vec<Option<String>> = Vec::new();
    let mut row_default: Option<String> = None;
    // Cellule ouverte : (style, genre, répétitions, texte, nombre de paragraphes)
    let mut cell: Option<(Option<String>, XKind, usize, String, usize)> = None;
    let mut skip = 0usize;

    let style_for = |name: Option<&str>| -> XStyle {
        let (c, t, p) = st.cell(name);
        let f = t.rfmt();
        let border = |i: usize| c.border[i].flatten();
        XStyle {
            bold: f.bold,
            italic: f.italic,
            underline: f.underline,
            strike: f.strike,
            size: t.size.unwrap_or(10.0),
            color: t.color,
            font: f.font,
            fill: c.fill,
            halign: p.align,
            valign: c.valign.unwrap_or(VAlign::Bottom),
            wrap: c.wrap.unwrap_or(false),
            border: [border(0), border(1), border(2), border(3)],
            num_fmt: 0,
        }
    };

    for t in tokenize(content) {
        if skip > 0 {
            match t {
                Tok::Open { empty: false, .. } => skip += 1,
                Tok::Close(_) => skip -= 1,
                _ => {}
            }
            continue;
        }
        match t {
            Tok::Open { name, attrs: a, empty } => match name {
                "table:table" => {
                    table += 1;
                    sh.names.push(decode_entities(attr(a, "table:name").unwrap_or(t!("Feuille"))));
                    active = table == sheet_idx as i64;
                    row = 0;
                    col_default.clear();
                }
                _ if !active => {}
                "table:table-column" => {
                    let rep = attr(a, "table:number-columns-repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
                    let w = attr(a, "table:style-name")
                        .and_then(|s| st.map.get(&format!("table-column/{s}")))
                        .and_then(|s| s.col_w);
                    let def = attr(a, "table:default-cell-style-name").map(String::from);
                    let hidden = attr(a, "table:visibility") == Some("collapse");
                    for _ in 0..rep.min(MAX_COLS + 1 - col_default.len().min(MAX_COLS + 1)) {
                        let c = col_default.len();
                        if let Some(w) = w {
                            sh.col_w.insert(c, col_units(w));
                        }
                        if hidden {
                            sh.hidden_cols.push(c);
                        }
                        col_default.push(def.clone());
                    }
                }
                "table:table-row" => {
                    col = 0;
                    row_rep = attr(a, "table:number-rows-repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
                    row_cells.clear();
                    row_default = attr(a, "table:default-cell-style-name").map(String::from);
                    if row < MAX_ROWS {
                        let h = attr(a, "table:style-name")
                            .and_then(|s| st.map.get(&format!("table-row/{s}")))
                            .and_then(|s| s.row_h);
                        for k in 0..row_rep.min(MAX_ROWS - row) {
                            if let Some(h) = h {
                                sh.row_h.insert(row + k, h);
                            }
                            if attr(a, "table:visibility") == Some("collapse") {
                                sh.hidden_rows.push(row + k);
                            }
                        }
                    }
                }
                "table:table-cell" | "table:covered-table-cell" => {
                    let rep = attr(a, "table:number-columns-repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
                    if name == "table:covered-table-cell" {
                        col += rep;
                        if !empty {
                            skip = 1;
                        }
                        continue;
                    }
                    let cs = attr(a, "table:number-columns-spanned").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
                    let rs = attr(a, "table:number-rows-spanned").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1);
                    if (cs > 1 || rs > 1) && row < MAX_ROWS && col < MAX_COLS {
                        sh.merges.push([row, col, row + rs - 1, col + cs - 1]);
                    }
                    let kind = match attr(a, "office:value-type") {
                        Some("float" | "percentage" | "currency" | "date" | "time") => XKind::Number,
                        Some("boolean") => XKind::Other,
                        _ => XKind::Text,
                    };
                    let style = attr(a, "table:style-name")
                        .map(String::from)
                        .or_else(|| row_default.clone())
                        .or_else(|| col_default.get(col).cloned().flatten());
                    if empty {
                        // Cellule vide mais colorée ou encadrée : on la garde
                        let s = style_for(style.as_deref());
                        if s.fill.is_some() || s.border.iter().any(Option::is_some) {
                            for k in 0..rep.min(MAX_COLS.saturating_sub(col)) {
                                row_cells.push(XCell { r: 0, c: col + k, text: String::new(), kind, st: s.clone() });
                            }
                        }
                        col += rep;
                    } else {
                        cell = Some((style, kind, rep, String::new(), 0));
                    }
                }
                "text:p" => {
                    if let Some(c) = &mut cell {
                        if c.4 > 0 {
                            c.3.push('\n');
                        }
                        c.4 += 1;
                    }
                }
                "text:s" => {
                    if let Some(c) = &mut cell {
                        let n = attr(a, "text:c").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(100);
                        c.3.push_str(&" ".repeat(n));
                    }
                }
                "text:tab" => {
                    if let Some(c) = &mut cell {
                        c.3.push_str("    ");
                    }
                }
                "office:annotation" => {
                    if !empty {
                        skip = 1;
                    }
                }
                _ => {}
            },
            Tok::Close(name) => match name {
                "table:table" => active = false,
                _ if !active => {}
                "table:table-cell" => {
                    if let Some((style, kind, rep, text, _)) = cell.take() {
                        let s = style_for(style.as_deref());
                        let keep = !text.is_empty() || s.fill.is_some() || s.border.iter().any(Option::is_some);
                        if keep {
                            for k in 0..rep.min(MAX_COLS.saturating_sub(col)) {
                                row_cells.push(XCell { r: 0, c: col + k, text: text.clone(), kind, st: s.clone() });
                            }
                            if col + rep > MAX_COLS && !text.is_empty() {
                                sh.truncated = true;
                            }
                        }
                        col += rep;
                    }
                }
                "table:table-row" => {
                    if !row_cells.is_empty() {
                        // Ligne répétée avec contenu : recopiée (dans la limite affichée)
                        if row + 1 > MAX_ROWS {
                            sh.truncated = true;
                        }
                        for k in 0..row_rep.min(MAX_ROWS.saturating_sub(row)) {
                            for c in &row_cells {
                                let mut c = c.clone();
                                c.r = row + k;
                                sh.nrows = sh.nrows.max(c.r + 1);
                                sh.ncols = sh.ncols.max(c.c + 1);
                                sh.cells.push(c);
                            }
                        }
                    }
                    row = row.saturating_add(row_rep);
                }
                _ => {}
            },
            Tok::Text(s) => {
                if active {
                    if let Some(c) = &mut cell {
                        c.3.push_str(&decode_entities(s));
                    }
                }
            }
        }
    }
    sh.current = sheet_idx.min(sh.names.len().saturating_sub(1));
    // Les fusions comptent dans la taille affichée
    for m in &sh.merges {
        sh.nrows = sh.nrows.max((m[2] + 1).min(MAX_ROWS));
        sh.ncols = sh.ncols.max((m[3] + 1).min(MAX_COLS));
    }
    if sh.names.is_empty() {
        sh.names.push(t!("Feuille1").into());
    }
    sh
}

#[cfg(test)]
mod tests {
    use super::*;

    const STYLES: &str = r##"<office:document-styles>
<office:font-face-decls><style:font-face style:name="Liberation Serif" svg:font-family="'Liberation Serif'" style:font-family-generic="roman"/></office:font-face-decls>
<office:styles>
<style:default-style style:family="paragraph"><style:text-properties style:font-name="Liberation Serif" fo:font-size="12pt"/></style:default-style>
<style:style style:name="Standard" style:family="paragraph"/>
<style:style style:name="Heading" style:family="paragraph" style:parent-style-name="Standard"><style:paragraph-properties fo:margin-top="0.423cm"/><style:text-properties fo:font-size="14pt"/></style:style>
<style:style style:name="Heading_20_1" style:family="paragraph" style:parent-style-name="Heading"><style:text-properties fo:font-size="130%" fo:font-weight="bold"/></style:style>
<style:style style:name="Default" style:family="table-cell"><style:text-properties fo:font-size="10pt"/></style:style>
<text:list-style style:name="Numbering_20_123"><text:list-level-style-number text:level="1" style:num-suffix="." style:num-format="1"/></text:list-style>
</office:styles>
<office:automatic-styles><style:page-layout style:name="pm1"><style:page-layout-properties fo:page-width="21.001cm" fo:page-height="29.7cm" fo:margin-left="2cm" fo:margin-right="2cm" fo:margin-top="2cm"/></style:page-layout></office:automatic-styles>
<office:master-styles><style:master-page style:name="Standard" style:page-layout-name="pm1"/></office:master-styles>
</office:document-styles>"##;

    #[test]
    fn texte_titres_listes_tableau() {
        let content = r##"<office:document-content>
<office:automatic-styles>
<style:style style:name="P1" style:family="paragraph" style:parent-style-name="Standard"><style:paragraph-properties fo:text-align="center"/></style:style>
<style:style style:name="P2" style:family="paragraph" style:parent-style-name="Standard"><style:paragraph-properties fo:break-before="page"/></style:style>
<style:style style:name="T1" style:family="text"><style:text-properties fo:font-weight="bold" fo:color="#c9211e"/></style:style>
<style:style style:name="ce1" style:family="table-cell"><style:table-cell-properties fo:background-color="#ffff00"/></style:style>
<text:list-style style:name="L1"><text:list-level-style-bullet text:level="1" text:bullet-char="•"/></text:list-style>
</office:automatic-styles>
<office:body><office:text>
<text:sequence-decls><text:sequence-decl text:name="Figure"/></text:sequence-decls>
<text:h text:style-name="Heading_20_1" text:outline-level="1">Titre</text:h>
<text:p text:style-name="P1">Bonjour <text:span text:style-name="T1">les&amp;élèves</text:span><text:s text:c="2"/>fin</text:p>
<text:list text:style-name="Numbering_20_123"><text:list-item><text:p>Un</text:p></text:list-item><text:list-item><text:p>Deux</text:p></text:list-item></text:list>
<text:list text:style-name="L1"><text:list-item><text:p>Puce</text:p></text:list-item></text:list>
<table:table table:name="T"><table:table-column table:number-columns-repeated="2"/>
<table:table-row><table:table-cell table:style-name="ce1"><text:p>A1</text:p></table:table-cell><table:table-cell><text:p>B1</text:p></table:table-cell></table:table-row>
</table:table>
<text:p text:style-name="P2">Page 2<draw:frame svg:width="5cm" svg:height="2cm"><draw:image xlink:href="Pictures/x.png"/></draw:frame></text:p>
<text:p>Zone<draw:frame><draw:text-box><text:p>caché</text:p></draw:text-box></draw:frame></text:p>
<text:p/>
</office:text></office:body></office:document-content>"##;
        let d = parse_doc(content, STYLES, false);
        assert!((d.page_w - 595.3).abs() < 1.0 && (d.margin_l - 56.7).abs() < 0.5);
        let paras: Vec<&Para> = d.blocks.iter().filter_map(|b| if let Block::Para(p) = b { Some(p) } else { None }).collect();
        // Titre : 14pt × 130 %, gras, niveau 1
        assert_eq!(paras[0].heading, Some(1));
        let Run::Text { f, .. } = &paras[0].runs[0] else { panic!() };
        assert!(f.bold && (f.size - 18.2).abs() < 0.01 && f.font == FontKind::Serif);
        // Paragraphe centré, morceau gras et rouge, espaces
        assert_eq!(paras[1].align, HAlign::Center);
        assert_eq!(paras[1].plain(), "Bonjour les&élèves  fin");
        let red = paras[1].runs.iter().any(|r| matches!(r, Run::Text { text, f } if text == "les&élèves" && f.bold && f.color == Rgb(0xc9, 0x21, 0x1e)));
        assert!(red);
        // Listes
        assert_eq!(paras[2].plain(), "1.  Un");
        assert_eq!(paras[3].plain(), "2.  Deux");
        assert_eq!(paras[4].plain(), "•  Puce");
        // Tableau avec cellule colorée
        let table = d.blocks.iter().find_map(|b| if let Block::Table(r) = b { Some(r) } else { None }).unwrap();
        assert_eq!(table[0].len(), 2);
        assert_eq!(table[0][0].fill, Some(Rgb(255, 255, 0)));
        assert_eq!(table[0][1].paras[0].plain(), "B1");
        // Saut de page puis image dans le paragraphe
        let i = d.blocks.iter().position(|b| matches!(b, Block::PageBreak)).unwrap();
        let Block::Para(p) = &d.blocks[i + 1] else { panic!() };
        assert!(p.runs.iter().any(|r| matches!(r, Run::Image { rid, w, .. } if rid == "Pictures/x.png" && (*w - 141.7).abs() < 0.5)));
        // Zone de texte flottante ignorée dans un texte
        assert!(!d.blocks.iter().any(|b| matches!(b, Block::Para(p) if p.plain().contains("caché"))));
        assert_eq!(d.image_ids(), vec!["Pictures/x.png".to_string()]);
    }

    #[test]
    fn presentation_une_page_par_diapositive() {
        let styles = r##"<office:document-styles><office:automatic-styles><style:page-layout style:name="PM1"><style:page-layout-properties fo:margin-top="0cm" fo:margin-left="0cm" fo:margin-right="0cm" fo:page-width="28cm" fo:page-height="15.75cm"/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Default" style:page-layout-name="PM1"/></office:master-styles></office:document-styles>"##;
        let content = r##"<office:document-content><office:body><office:presentation>
<draw:page draw:name="page1"><draw:frame presentation:class="title"><draw:text-box><text:p>Bienvenue</text:p></draw:text-box></draw:frame>
<draw:frame><draw:text-box><text:list><text:list-item><text:p>Point</text:p></text:list-item></text:list></draw:text-box></draw:frame>
<presentation:notes><draw:frame><draw:text-box><text:p>Notes</text:p></draw:text-box></draw:frame></presentation:notes></draw:page>
<draw:page draw:name="page2"><draw:frame><draw:text-box><text:p>Deuxième</text:p></draw:text-box></draw:frame></draw:page>
</office:presentation></office:body></office:document-content>"##;
        let d = parse_doc(content, styles, true);
        assert!(d.page_w > d.page_h);
        assert_eq!(d.margin_l, 28.0);
        let texts: Vec<String> = d.blocks.iter().map(|b| match b {
            Block::Para(p) => p.plain(),
            Block::PageBreak => "|".into(),
            _ => String::new(),
        }).collect();
        assert_eq!(texts, ["Bienvenue", "•  Point", "|", "Deuxième"]);
        let Block::Para(p) = &d.blocks[0] else { panic!() };
        assert_eq!(p.base_size, 32.0);
    }

    #[test]
    fn classeur_valeurs_styles_fusions() {
        let content = r##"<office:document-content>
<office:automatic-styles>
<style:style style:name="co1" style:family="table-column"><style:table-column-properties style:column-width="4cm"/></style:style>
<style:style style:name="ro1" style:family="table-row"><style:table-row-properties style:row-height="0.8cm"/></style:style>
<style:style style:name="ce1" style:family="table-cell" style:parent-style-name="Default"><style:table-cell-properties fo:background-color="#dddddd" fo:border="0.06pt solid #000000"/><style:paragraph-properties fo:text-align="center"/><style:text-properties fo:font-weight="bold"/></style:style>
</office:automatic-styles>
<office:body><office:spreadsheet>
<table:table table:name="Notes"><table:table-column table:style-name="co1"/><table:table-column table:number-columns-repeated="1023"/>
<table:table-row table:style-name="ro1"><table:table-cell table:style-name="ce1" table:number-columns-spanned="2" office:value-type="string"><text:p>Élève</text:p></table:table-cell><table:covered-table-cell/><table:table-cell table:number-columns-repeated="1022"/></table:table-row>
<table:table-row><table:table-cell office:value-type="string"><text:p>Ana</text:p></table:table-cell><table:table-cell office:value-type="float" office:value="5.5"><text:p>5,5</text:p></table:table-cell></table:table-row>
<table:table-row table:number-rows-repeated="1048574"><table:table-cell table:number-columns-repeated="1024"/></table:table-row>
</table:table>
<table:table table:name="Résumé &amp; total"><table:table-row><table:table-cell><text:p>x</text:p></table:table-cell></table:table-row></table:table>
</office:spreadsheet></office:body></office:document-content>"##;
        let s = parse_sheet(content, STYLES, 0);
        assert_eq!(s.names, ["Notes", "Résumé & total"]);
        assert_eq!((s.nrows, s.ncols), (2, 2));
        assert_eq!(s.merges, vec![[0, 0, 0, 1]]);
        let title = &s.cells[0];
        assert_eq!(title.text, "Élève");
        assert!(title.st.bold && title.st.fill == Some(Rgb(0xdd, 0xdd, 0xdd)) && title.st.halign == Some(HAlign::Center));
        assert!(title.st.border[0].is_some());
        assert_eq!(title.st.size, 10.0);
        let n = s.cells.iter().find(|c| c.text == "5,5").unwrap();
        assert_eq!((n.r, n.c, n.kind), (1, 1, XKind::Number));
        assert!((s.col_w[&0] - col_units(113.4)).abs() < 0.01);
        assert!((s.row_h[&0] - 22.7).abs() < 0.1);
        assert!(!s.truncated);
        let s2 = parse_sheet(content, STYLES, 1);
        assert_eq!(s2.current, 1);
        assert_eq!(s2.cells[0].text, "x");
    }

    #[test]
    fn longueurs() {
        assert!((length_pt("2.54cm").unwrap() - 72.0).abs() < 0.01);
        assert_eq!(length_pt("12pt"), Some(12.0));
        assert_eq!(length_pt("1in"), Some(72.0));
        assert_eq!(length_pt("auto"), None);
        assert_eq!(counter(4, "i"), "iv");
        assert_eq!(counter(28, "a"), "ab");
    }
}
