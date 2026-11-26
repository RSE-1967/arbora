//! Analyse des documents Word (.docx) et classeurs Excel (.xlsx).
//! Ce module ne dépend d'aucune crate externe : il lit le XML à la main
//! et produit une description du document que `office.rs` dessine ensuite.

use std::collections::HashMap;

// ===========================================================================
// Types communs
// ===========================================================================

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const BLACK: Rgb = Rgb(0, 0, 0);
    pub const WHITE: Rgb = Rgb(255, 255, 255);

    /// "FF0000", "#FF0000" ou "FFFF0000" (ARGB d'Excel)
    pub fn from_hex(s: &str) -> Option<Rgb> {
        let s = s.trim().trim_start_matches('#');
        let s = if s.len() == 8 { &s[2..] } else { s };
        if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let v = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
        Some(Rgb(v(0)?, v(2)?, v(4)?))
    }

    /// Teinte Office : négatif = plus sombre, positif = plus clair.
    pub fn tint(self, t: f64) -> Rgb {
        let f = |c: u8| -> u8 {
            let c = c as f64;
            let v = if t < 0.0 { c * (1.0 + t) } else { c + (255.0 - c) * t };
            v.round().clamp(0.0, 255.0) as u8
        };
        Rgb(f(self.0), f(self.1), f(self.2))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum HAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum VAlign {
    Top,
    Center,
    #[default]
    Bottom,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum FontKind {
    #[default]
    Sans,
    Serif,
    Mono,
}

pub fn classify_font(name: &str) -> FontKind {
    let n = name.to_lowercase();
    if ["mono", "courier", "consolas", "menlo", "code", "fixed"].iter().any(|k| n.contains(k)) {
        FontKind::Mono
    } else if n.contains("sans") {
        FontKind::Sans
    } else if ["times", "serif", "cambria", "georgia", "garamond", "caladea", "book", "palatino", "tinos"]
        .iter()
        .any(|k| n.contains(k))
    {
        FontKind::Serif
    } else {
        FontKind::Sans
    }
}

// ===========================================================================
// Lecture XML minimale
// ===========================================================================

#[derive(Debug, PartialEq)]
pub enum Tok<'a> {
    Open { name: &'a str, attrs: &'a str, empty: bool },
    Close(&'a str),
    Text(&'a str),
}

pub fn tokenize(xml: &str) -> Vec<Tok<'_>> {
    let mut out = Vec::new();
    let n = xml.len();
    let mut i = 0;
    while i < n {
        let rest = &xml[i..];
        if rest.starts_with('<') {
            if rest.starts_with("<!--") {
                match rest.find("-->") {
                    Some(j) => {
                        i += j + 3;
                        continue;
                    }
                    None => break,
                }
            }
            if rest.starts_with("<![CDATA[") {
                match rest.find("]]>") {
                    Some(j) => {
                        out.push(Tok::Text(&rest[9..j]));
                        i += j + 3;
                        continue;
                    }
                    None => break,
                }
            }
            let end = match find_tag_end(rest) {
                Some(j) => j,
                None => break,
            };
            let inner = &rest[1..end];
            i += end + 1;
            if inner.starts_with('?') || inner.starts_with('!') {
                continue;
            }
            if let Some(name) = inner.strip_prefix('/') {
                out.push(Tok::Close(name.trim()));
                continue;
            }
            let empty = inner.ends_with('/');
            let inner = if empty { &inner[..inner.len() - 1] } else { inner };
            let (name, attrs) = match inner.find(|c: char| c.is_whitespace()) {
                Some(k) => (&inner[..k], &inner[k..]),
                None => (inner, ""),
            };
            out.push(Tok::Open { name, attrs, empty });
        } else {
            let j = rest.find('<').unwrap_or(rest.len());
            out.push(Tok::Text(&rest[..j]));
            i += j;
        }
    }
    out
}

/// Position du '>' qui ferme la balise, en ignorant ceux entre guillemets.
fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(i),
            None => {}
        }
    }
    None
}

pub fn attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let mut start = 0;
    while let Some(pos) = attrs[start..].find(name) {
        let i = start + pos;
        let before_ok = i == 0 || attrs.as_bytes()[i - 1].is_ascii_whitespace();
        let after = attrs[i + name.len()..].trim_start();
        if before_ok && after.starts_with('=') {
            let r = after[1..].trim_start();
            let q = r.chars().next()?;
            if q == '"' || q == '\'' {
                let body = &r[1..];
                let e = body.find(q)?;
                return Some(&body[..e]);
            }
        }
        start = i + name.len();
    }
    None
}

fn attr_f(attrs: &str, name: &str) -> Option<f64> {
    attr(attrs, name).and_then(|v| v.trim().parse::<f64>().ok())
}

pub fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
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

/// Interrupteur Word : <w:b/> = vrai, <w:b w:val="0"/> = faux.
fn on_off(attrs: &str) -> bool {
    !matches!(attr(attrs, "w:val"), Some("0") | Some("false") | Some("off") | Some("none"))
}

/// Relations (Id -> cible) d'un fichier .rels
pub fn parse_rels(xml: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for t in tokenize(xml) {
        if let Tok::Open { name, attrs, .. } = t {
            if name.ends_with("Relationship") {
                if attr(attrs, "TargetMode") == Some("External") {
                    continue;
                }
                if let (Some(id), Some(target)) = (attr(attrs, "Id"), attr(attrs, "Target")) {
                    m.insert(id.to_string(), target.to_string());
                }
            }
        }
    }
    m
}

/// Chemin dans l'archive d'une cible de relation, relative à `base` ("word/").
pub fn resolve_target(base: &str, target: &str) -> String {
    let joined = if let Some(abs) = target.strip_prefix('/') {
        abs.to_string()
    } else {
        format!("{}{}", base, target)
    };
    let mut parts: Vec<&str> = Vec::new();
    for p in joined.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(p),
        }
    }
    parts.join("/")
}

// ===========================================================================
// WORD (.docx)
// ===========================================================================

/// Mise en forme de caractères (None = hérité).
#[derive(Clone, Copy, Default, Debug)]
pub struct Fmt {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strike: Option<bool>,
    pub size: Option<f32>,
    pub color: Option<Rgb>,
    pub highlight: Option<Rgb>,
    pub font: Option<FontKind>,
    pub caps: Option<bool>,
    pub vert: Option<i8>,
}

impl Fmt {
    fn merge(&mut self, o: &Fmt) {
        macro_rules! m {
            ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f; } )* };
        }
        m!(bold, italic, underline, strike, size, color, highlight, font, caps, vert);
    }
}

/// Mise en forme de paragraphe (en points).
#[derive(Clone, Copy, Default, Debug)]
pub struct PFmt {
    pub align: Option<HAlign>,
    pub before: Option<f32>,
    pub after: Option<f32>,
    pub indent: Option<f32>,
    pub first: Option<f32>,
    pub line: Option<f32>,
}

impl PFmt {
    fn merge(&mut self, o: &PFmt) {
        macro_rules! m {
            ($($f:ident),*) => { $( if o.$f.is_some() { self.$f = o.$f; } )* };
        }
        m!(align, before, after, indent, first, line);
    }
}

fn highlight_color(name: &str) -> Option<Rgb> {
    let hex = match name {
        "yellow" => "FFFF00",
        "green" => "00FF00",
        "cyan" => "00FFFF",
        "magenta" => "FF00FF",
        "blue" => "0000FF",
        "red" => "FF0000",
        "darkBlue" => "000080",
        "darkCyan" => "008080",
        "darkGreen" => "008000",
        "darkMagenta" => "800080",
        "darkRed" => "800000",
        "darkYellow" => "808000",
        "darkGray" => "808080",
        "lightGray" => "C0C0C0",
        "black" => "000000",
        "white" => "FFFFFF",
        _ => return None,
    };
    Rgb::from_hex(hex)
}

fn apply_rpr(f: &mut Fmt, name: &str, attrs: &str) {
    match name {
        "w:b" => f.bold = Some(on_off(attrs)),
        "w:i" => f.italic = Some(on_off(attrs)),
        "w:u" => f.underline = Some(attr(attrs, "w:val").map(|v| v != "none").unwrap_or(true)),
        "w:strike" | "w:dstrike" => f.strike = Some(on_off(attrs)),
        "w:caps" | "w:smallCaps" => f.caps = Some(on_off(attrs)),
        "w:sz" => {
            if let Some(v) = attr_f(attrs, "w:val") {
                f.size = Some((v / 2.0) as f32);
            }
        }
        "w:color" => {
            if let Some(v) = attr(attrs, "w:val") {
                f.color = if v == "auto" { None } else { Rgb::from_hex(v) };
            }
        }
        "w:highlight" => f.highlight = attr(attrs, "w:val").and_then(highlight_color),
        "w:shd" => {
            if let Some(fill) = attr(attrs, "w:fill") {
                if fill != "auto" {
                    f.highlight = Rgb::from_hex(fill);
                }
            }
        }
        "w:rFonts" => {
            if let Some(n) = attr(attrs, "w:ascii").or_else(|| attr(attrs, "w:hAnsi")) {
                f.font = Some(classify_font(n));
            }
        }
        "w:vertAlign" => {
            f.vert = Some(match attr(attrs, "w:val") {
                Some("superscript") => 1,
                Some("subscript") => -1,
                _ => 0,
            })
        }
        _ => {}
    }
}

fn apply_ppr(p: &mut PFmt, name: &str, attrs: &str) {
    match name {
        "w:jc" => {
            p.align = Some(match attr(attrs, "w:val") {
                Some("center") => HAlign::Center,
                Some("right") | Some("end") => HAlign::Right,
                _ => HAlign::Left,
            })
        }
        "w:spacing" => {
            if let Some(v) = attr_f(attrs, "w:before") {
                p.before = Some((v / 20.0) as f32);
            }
            if let Some(v) = attr_f(attrs, "w:after") {
                p.after = Some((v / 20.0) as f32);
            }
            if let Some(v) = attr_f(attrs, "w:line") {
                if matches!(attr(attrs, "w:lineRule"), None | Some("auto")) {
                    p.line = Some((v / 240.0) as f32);
                }
            }
        }
        "w:ind" => {
            if let Some(v) = attr_f(attrs, "w:left").or_else(|| attr_f(attrs, "w:start")) {
                p.indent = Some((v / 20.0) as f32);
            }
            if let Some(v) = attr_f(attrs, "w:firstLine") {
                p.first = Some((v / 20.0) as f32);
            }
            if let Some(v) = attr_f(attrs, "w:hanging") {
                p.first = Some(-(v / 20.0) as f32);
            }
        }
        _ => {}
    }
}

#[derive(Default, Clone, Debug)]
struct StyleDef {
    name: String,
    based_on: Option<String>,
    /// Numérotation définie dans le style (listes à puces ou numérotées)
    num: Option<(String, u32)>,
    r: Fmt,
    p: PFmt,
}

#[derive(Default, Debug)]
pub struct DocStyles {
    def_r: Fmt,
    def_p: PFmt,
    styles: HashMap<String, StyleDef>,
    default_para: Option<String>,
}

impl DocStyles {
    pub fn parse(xml: &str) -> Self {
        let mut s = DocStyles::default();
        #[derive(PartialEq)]
        enum Mode {
            None,
            DefR,
            DefP,
        }
        let mut mode = Mode::None;
        let mut cur: Option<(String, StyleDef)> = None;
        let (mut in_r, mut in_p) = (false, false);
        for t in tokenize(xml) {
            match t {
                Tok::Open { name, attrs, empty } => match name {
                    "w:rPrDefault" => mode = Mode::DefR,
                    "w:pPrDefault" => mode = Mode::DefP,
                    "w:style" => {
                        let id = attr(attrs, "w:styleId").unwrap_or("").to_string();
                        let is_para = attr(attrs, "w:type") == Some("paragraph");
                        if is_para && attr(attrs, "w:default") == Some("1") {
                            s.default_para = Some(id.clone());
                        }
                        cur = Some((id, StyleDef::default()));
                        if empty {
                            if let Some((id, d)) = cur.take() {
                                s.styles.insert(id, d);
                            }
                        }
                    }
                    "w:rPr" => in_r = !empty,
                    "w:pPr" => in_p = !empty,
                    "w:name" => {
                        if let Some((_, d)) = &mut cur {
                            d.name = attr(attrs, "w:val").unwrap_or("").to_string();
                        }
                    }
                    "w:basedOn" => {
                        if let Some((_, d)) = &mut cur {
                            d.based_on = attr(attrs, "w:val").map(String::from);
                        }
                    }
                    "w:numId" if in_p => {
                        if let Some((_, d)) = &mut cur {
                            let lvl = d.num.as_ref().map(|n| n.1).unwrap_or(0);
                            d.num = attr(attrs, "w:val").map(|v| (v.to_string(), lvl));
                        }
                    }
                    "w:ilvl" if in_p => {
                        if let Some((_, d)) = &mut cur {
                            let l = attr(attrs, "w:val").and_then(|v| v.parse().ok()).unwrap_or(0);
                            match &mut d.num {
                                Some(n) => n.1 = l,
                                None => d.num = Some((String::new(), l)),
                            }
                        }
                    }
                    _ => {
                        if in_r {
                            match (&mut cur, &mode) {
                                (Some((_, d)), _) => apply_rpr(&mut d.r, name, attrs),
                                (None, Mode::DefR) => apply_rpr(&mut s.def_r, name, attrs),
                                _ => {}
                            }
                        } else if in_p {
                            match (&mut cur, &mode) {
                                (Some((_, d)), _) => apply_ppr(&mut d.p, name, attrs),
                                (None, Mode::DefP) => apply_ppr(&mut s.def_p, name, attrs),
                                _ => {}
                            }
                        }
                    }
                },
                Tok::Close(name) => match name {
                    "w:rPrDefault" | "w:pPrDefault" => mode = Mode::None,
                    "w:rPr" => in_r = false,
                    "w:pPr" => in_p = false,
                    "w:style" => {
                        if let Some((id, d)) = cur.take() {
                            s.styles.insert(id, d);
                        }
                    }
                    _ => {}
                },
                Tok::Text(_) => {}
            }
        }
        s
    }

    /// Mise en forme cumulée d'un style et de ses parents, et nom du style.
    fn chain(&self, id: &str) -> (PFmt, Fmt, String) {
        let mut ids: Vec<String> = Vec::new();
        let mut cur = Some(id.to_string());
        while let Some(c) = cur {
            if ids.len() > 10 || ids.contains(&c) {
                break;
            }
            let next = self.styles.get(&c).and_then(|s| s.based_on.clone());
            ids.push(c);
            cur = next;
        }
        let mut p = PFmt::default();
        let mut r = Fmt::default();
        for c in ids.iter().rev() {
            if let Some(s) = self.styles.get(c) {
                p.merge(&s.p);
                r.merge(&s.r);
            }
        }
        let name = self.styles.get(id).map(|s| s.name.clone()).unwrap_or_default();
        (p, r, name)
    }

    /// Numérotation héritée du style ou de ses parents
    fn num(&self, id: &str) -> Option<(String, u32)> {
        let mut cur = Some(id.to_string());
        for _ in 0..10 {
            let s = self.styles.get(cur.as_ref()?)?;
            if let Some((n, l)) = &s.num {
                if !n.is_empty() {
                    return Some((n.clone(), *l));
                }
            }
            cur = s.based_on.clone();
        }
        None
    }
}

/// 0 = titre du document, 1..9 = titre de niveau N
fn heading_level(style_name: &str) -> Option<u8> {
    let n = style_name.to_lowercase();
    if n == "title" || n == "titre" {
        return Some(0);
    }
    for prefix in ["heading ", "titre "] {
        if let Some(rest) = n.strip_prefix(prefix) {
            return rest.trim().parse::<u8>().ok();
        }
    }
    None
}

#[derive(Default, Debug)]
pub struct Numbering {
    nums: HashMap<String, String>,
    levels: HashMap<(String, u32), (String, String)>,
}

impl Numbering {
    pub fn parse(xml: &str) -> Self {
        let mut n = Numbering::default();
        let mut abs: Option<String> = None;
        let mut lvl: Option<u32> = None;
        let mut fmt = String::new();
        let mut text = String::new();
        let mut num: Option<String> = None;
        for t in tokenize(xml) {
            match t {
                Tok::Open { name, attrs, empty } => match name {
                    "w:abstractNum" => abs = attr(attrs, "w:abstractNumId").map(String::from),
                    "w:lvl" => {
                        lvl = attr(attrs, "w:ilvl").and_then(|v| v.parse().ok());
                        fmt = "decimal".into();
                        text = String::new();
                        if empty {
                            lvl = None;
                        }
                    }
                    "w:numFmt" => fmt = attr(attrs, "w:val").unwrap_or("decimal").to_string(),
                    "w:lvlText" => text = attr(attrs, "w:val").unwrap_or("").to_string(),
                    "w:num" => num = attr(attrs, "w:numId").map(String::from),
                    "w:abstractNumId" => {
                        if let (Some(id), Some(a)) = (&num, attr(attrs, "w:val")) {
                            n.nums.insert(id.clone(), a.to_string());
                        }
                    }
                    _ => {}
                },
                Tok::Close(name) => match name {
                    "w:lvl" => {
                        if let (Some(a), Some(l)) = (&abs, lvl) {
                            n.levels.insert((a.clone(), l), (fmt.clone(), text.clone()));
                        }
                        lvl = None;
                    }
                    "w:abstractNum" => abs = None,
                    "w:num" => num = None,
                    _ => {}
                },
                Tok::Text(_) => {}
            }
        }
        n
    }

    fn label(&self, num_id: &str, ilvl: u32, counters: &mut HashMap<String, [u32; 9]>) -> Option<String> {
        if num_id == "0" {
            return None;
        }
        let abs = self.nums.get(num_id)?;
        let l = (ilvl as usize).min(8);
        let c = counters.entry(num_id.to_string()).or_insert([0; 9]);
        c[l] += 1;
        for d in c.iter_mut().skip(l + 1) {
            *d = 0;
        }
        let (fmt, text) = self
            .levels
            .get(&(abs.clone(), l as u32))
            .cloned()
            .unwrap_or(("bullet".into(), String::new()));
        if fmt == "bullet" || fmt == "none" {
            return Some(["•", "◦", "▪"][l % 3].to_string());
        }
        let mut out = if text.is_empty() { format!("%{}.", l + 1) } else { text };
        for k in 0..=l {
            let kf = self
                .levels
                .get(&(abs.clone(), k as u32))
                .map(|x| x.0.clone())
                .unwrap_or_else(|| "decimal".into());
            let v = c[k].max(1);
            out = out.replace(&format!("%{}", k + 1), &format_counter(v, &kf));
        }
        Some(out)
    }
}

fn format_counter(v: u32, fmt: &str) -> String {
    match fmt {
        "lowerLetter" => letters(v).to_lowercase(),
        "upperLetter" => letters(v),
        "lowerRoman" => roman(v).to_lowercase(),
        "upperRoman" => roman(v),
        _ => v.to_string(),
    }
}

fn letters(mut v: u32) -> String {
    let mut s = Vec::new();
    while v > 0 {
        v -= 1;
        s.push((b'A' + (v % 26) as u8) as char);
        v /= 26;
    }
    s.iter().rev().collect()
}

fn roman(mut v: u32) -> String {
    const T: [(u32, &str); 13] = [
        (1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"), (90, "XC"),
        (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"), (4, "IV"), (1, "I"),
    ];
    let mut s = String::new();
    for (n, r) in T {
        while v >= n {
            s.push_str(r);
            v -= n;
        }
    }
    s
}

/// Mise en forme finale d'un morceau de texte.
#[derive(Clone, Debug, PartialEq)]
pub struct RFmt {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub size: f32,
    pub color: Rgb,
    pub highlight: Option<Rgb>,
    pub font: FontKind,
    pub vert: i8,
}

impl RFmt {
    fn from(f: &Fmt) -> Self {
        RFmt {
            bold: f.bold.unwrap_or(false),
            italic: f.italic.unwrap_or(false),
            underline: f.underline.unwrap_or(false),
            strike: f.strike.unwrap_or(false),
            size: f.size.unwrap_or(11.0),
            color: f.color.unwrap_or(Rgb::BLACK),
            highlight: f.highlight,
            font: f.font.unwrap_or_default(),
            vert: f.vert.unwrap_or(0),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Run {
    Text { text: String, f: RFmt },
    /// Image : identifiant de relation et taille en points
    Image { rid: String, w: f32, h: f32 },
}

#[derive(Clone, Debug)]
pub struct Para {
    pub runs: Vec<Run>,
    pub align: HAlign,
    pub before: f32,
    pub after: f32,
    pub indent: f32,
    pub first: f32,
    pub line: f32,
    pub base_size: f32,
    pub heading: Option<u8>,
}

impl Para {
    pub fn plain(&self) -> String {
        self.runs
            .iter()
            .filter_map(|r| match r {
                Run::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub paras: Vec<Para>,
    pub span: usize,
    pub fill: Option<Rgb>,
}

#[derive(Clone, Debug)]
pub enum Block {
    Para(Para),
    Table(Vec<Vec<Cell>>),
    PageBreak,
}

#[derive(Clone, Debug)]
pub struct DocModel {
    pub blocks: Vec<Block>,
    /// Largeur de page et marges en points
    pub page_w: f32,
    pub page_h: f32,
    pub margin_l: f32,
    pub margin_r: f32,
    pub margin_t: f32,
    pub truncated: bool,
}

impl DocModel {
    pub fn image_ids(&self) -> Vec<String> {
        let mut v = Vec::new();
        let mut visit = |p: &Para| {
            for r in &p.runs {
                if let Run::Image { rid, .. } = r {
                    if !v.contains(rid) {
                        v.push(rid.clone());
                    }
                }
            }
        };
        for b in &self.blocks {
            match b {
                Block::Para(p) => visit(p),
                Block::Table(rows) => {
                    for row in rows {
                        for c in row {
                            for p in &c.paras {
                                visit(p);
                            }
                        }
                    }
                }
                Block::PageBreak => {}
            }
        }
        v
    }

    pub fn word_count(&self) -> usize {
        let mut n = 0;
        for b in &self.blocks {
            match b {
                Block::Para(p) => n += p.plain().split_whitespace().count(),
                Block::Table(rows) => {
                    for row in rows {
                        for c in row {
                            for p in &c.paras {
                                n += p.plain().split_whitespace().count();
                            }
                        }
                    }
                }
                Block::PageBreak => {}
            }
        }
        n
    }
}

enum RawRun {
    Text(String),
    Image(String, f32, f32),
}

#[derive(Default)]
struct ParaBuilder {
    style: Option<String>,
    p: PFmt,
    num_id: Option<String>,
    ilvl: u32,
    runs: Vec<(Option<String>, Fmt, RawRun)>,
    page_break: bool,
}

#[derive(Default)]
struct TableBuilder {
    rows: Vec<Vec<Cell>>,
    cell: Option<Cell>,
}

const MAX_BLOCKS: usize = 600;

fn resolve_para(
    pb: ParaBuilder,
    st: &DocStyles,
    num: &Numbering,
    counters: &mut HashMap<String, [u32; 9]>,
) -> Para {
    let style_id = pb.style.clone().or_else(|| st.default_para.clone());
    let (sp, sr, sname) = style_id.as_deref().map(|id| st.chain(id)).unwrap_or_default();
    let mut p = st.def_p;
    p.merge(&sp);
    p.merge(&pb.p);
    let mut base = st.def_r;
    base.merge(&sr);

    let heading = heading_level(&sname);
    if let Some(l) = heading {
        // Valeurs de Word si le document ne les précise pas
        if sr.size.is_none() {
            base.size = Some(match l {
                0 => 28.0,
                1 => 16.0,
                2 => 13.0,
                _ => 12.0,
            });
        }
        if l > 0 && sr.color.is_none() {
            base.color = Some(Rgb(0x2f, 0x54, 0x96));
        }
    }

    let mut runs = Vec::new();
    let list = match &pb.num_id {
        Some(id) => Some((id.clone(), pb.ilvl)),
        None => style_id.as_deref().and_then(|id| st.num(id)),
    };
    if let Some((id, ilvl)) = &list {
        if let Some(lbl) = num.label(id, *ilvl, counters) {
            runs.push(Run::Text { text: format!("{}  ", lbl), f: RFmt::from(&base) });
            if p.indent.is_none() {
                p.indent = Some(18.0 * (*ilvl as f32 + 1.0));
            }
        }
    }
    for (rs, f, raw) in pb.runs {
        let mut ff = base;
        if let Some(r) = rs {
            let (_, rr, _) = st.chain(&r);
            ff.merge(&rr);
        }
        ff.merge(&f);
        match raw {
            RawRun::Text(t) => {
                let t = if ff.caps == Some(true) { t.to_uppercase() } else { t };
                let rf = RFmt::from(&ff);
                // Fusionne avec le morceau précédent s'il a la même mise en forme
                if let Some(Run::Text { text, f }) = runs.last_mut() {
                    if *f == rf {
                        text.push_str(&t);
                        continue;
                    }
                }
                runs.push(Run::Text { text: t, f: rf });
            }
            RawRun::Image(rid, w, h) => runs.push(Run::Image { rid, w, h }),
        }
    }
    Para {
        runs,
        align: p.align.unwrap_or_default(),
        before: p.before.unwrap_or(0.0),
        after: p.after.unwrap_or(0.0),
        indent: p.indent.unwrap_or(0.0),
        first: p.first.unwrap_or(0.0),
        line: p.line.unwrap_or(1.0),
        base_size: base.size.unwrap_or(11.0),
        heading,
    }
}

pub fn parse_document(xml: &str, st: &DocStyles, num: &Numbering) -> DocModel {
    let mut doc = DocModel {
        blocks: Vec::new(),
        page_w: 595.0,
        page_h: 842.0,
        margin_l: 72.0,
        margin_r: 72.0,
        margin_t: 72.0,
        truncated: false,
    };
    let mut counters: HashMap<String, [u32; 9]> = HashMap::new();
    let mut skip: Option<(&str, usize)> = None;
    let mut para: Option<ParaBuilder> = None;
    let mut run: Option<(Option<String>, Fmt)> = None;
    let mut drawing: Option<(Option<String>, f32, f32)> = None;
    let mut tables: Vec<TableBuilder> = Vec::new();
    let (mut in_ppr, mut in_rpr, mut in_t, mut in_tcpr) = (false, false, false, false);

    for t in tokenize(xml) {
        if doc.blocks.len() >= MAX_BLOCKS {
            doc.truncated = true;
            break;
        }
        // Zones ignorées : zones de texte, contenu de repli, texte supprimé
        if let Some((sname, depth)) = skip {
            match &t {
                Tok::Open { name, empty: false, .. } if *name == sname => skip = Some((sname, depth + 1)),
                Tok::Close(n) if *n == sname => {
                    skip = if depth == 0 { None } else { Some((sname, depth - 1)) }
                }
                _ => {}
            }
            continue;
        }
        match t {
            Tok::Open { name, attrs, empty } => match name {
                "w:txbxContent" | "mc:Fallback" | "w:del" | "w:moveFrom" => {
                    if !empty {
                        skip = Some((name, 0));
                    }
                }
                "w:p" => {
                    para = Some(ParaBuilder::default());
                    if empty {
                        finish_para(&mut para, &mut tables, &mut doc, st, num, &mut counters);
                    }
                }
                "w:pPr" => in_ppr = !empty,
                "w:rPr" => in_rpr = !empty,
                "w:r" => run = if empty { None } else { Some((None, Fmt::default())) },
                "w:t" => in_t = !empty,
                "w:tab" if !in_ppr => push_text(&mut para, &run, "\t"),
                "w:br" => {
                    if attr(attrs, "w:type") == Some("page") {
                        if let Some(pb) = &mut para {
                            pb.page_break = true;
                        }
                    } else {
                        push_text(&mut para, &run, "\n");
                    }
                }
                "w:cr" => push_text(&mut para, &run, "\n"),
                "w:drawing" => drawing = Some((None, 0.0, 0.0)),
                "wp:extent" => {
                    if let Some(d) = &mut drawing {
                        d.1 = attr_f(attrs, "cx").unwrap_or(0.0) as f32 / 12700.0;
                        d.2 = attr_f(attrs, "cy").unwrap_or(0.0) as f32 / 12700.0;
                    }
                }
                "a:blip" => {
                    if let Some(d) = &mut drawing {
                        d.0 = attr(attrs, "r:embed").map(String::from);
                    }
                }
                "w:tbl" => tables.push(TableBuilder::default()),
                "w:tr" => {
                    if let Some(tb) = tables.last_mut() {
                        tb.rows.push(Vec::new());
                    }
                }
                "w:tc" => {
                    if let Some(tb) = tables.last_mut() {
                        tb.cell = Some(Cell { paras: Vec::new(), span: 1, fill: None });
                    }
                }
                "w:tcPr" => in_tcpr = !empty,
                "w:gridSpan" if in_tcpr => {
                    if let Some(c) = tables.last_mut().and_then(|tb| tb.cell.as_mut()) {
                        c.span = attr(attrs, "w:val").and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
                    }
                }
                "w:shd" if in_tcpr => {
                    if let Some(c) = tables.last_mut().and_then(|tb| tb.cell.as_mut()) {
                        c.fill = attr(attrs, "w:fill").filter(|f| *f != "auto").and_then(Rgb::from_hex);
                    }
                }
                "w:pgSz" => {
                    if let Some(w) = attr_f(attrs, "w:w") {
                        doc.page_w = (w / 20.0) as f32;
                    }
                    if let Some(h) = attr_f(attrs, "w:h") {
                        doc.page_h = (h / 20.0) as f32;
                    }
                }
                "w:pgMar" => {
                    if let Some(v) = attr_f(attrs, "w:left") {
                        doc.margin_l = (v / 20.0) as f32;
                    }
                    if let Some(v) = attr_f(attrs, "w:right") {
                        doc.margin_r = (v / 20.0) as f32;
                    }
                    if let Some(v) = attr_f(attrs, "w:top") {
                        doc.margin_t = (v / 20.0).abs() as f32;
                    }
                }
                "w:pStyle" if in_ppr => {
                    if let Some(pb) = &mut para {
                        pb.style = attr(attrs, "w:val").map(String::from);
                    }
                }
                "w:numId" if in_ppr => {
                    if let Some(pb) = &mut para {
                        pb.num_id = attr(attrs, "w:val").map(String::from);
                    }
                }
                "w:ilvl" if in_ppr => {
                    if let Some(pb) = &mut para {
                        pb.ilvl = attr(attrs, "w:val").and_then(|v| v.parse().ok()).unwrap_or(0);
                    }
                }
                "w:rStyle" if in_rpr => {
                    if let Some((rs, _)) = &mut run {
                        *rs = attr(attrs, "w:val").map(String::from);
                    }
                }
                _ => {
                    if in_rpr {
                        if let Some((_, f)) = &mut run {
                            apply_rpr(f, name, attrs);
                        }
                    } else if in_ppr {
                        if let Some(pb) = &mut para {
                            apply_ppr(&mut pb.p, name, attrs);
                        }
                    }
                }
            },
            Tok::Close(name) => match name {
                "w:pPr" => in_ppr = false,
                "w:rPr" => in_rpr = false,
                "w:t" => in_t = false,
                "w:tcPr" => in_tcpr = false,
                "w:r" => run = None,
                "w:drawing" => {
                    if let Some((Some(rid), w, h)) = drawing.take() {
                        if let Some(pb) = &mut para {
                            pb.runs.push((None, Fmt::default(), RawRun::Image(rid, w, h)));
                        }
                    }
                }
                "w:p" => finish_para(&mut para, &mut tables, &mut doc, st, num, &mut counters),
                "w:tc" => {
                    if let Some(tb) = tables.last_mut() {
                        if let Some(c) = tb.cell.take() {
                            if let Some(row) = tb.rows.last_mut() {
                                row.push(c);
                            }
                        }
                    }
                }
                "w:tbl" => {
                    if let Some(tb) = tables.pop() {
                        match tables.last_mut() {
                            // Tableau imbriqué : son texte va dans la cellule parente
                            Some(parent) => {
                                if let Some(pc) = parent.cell.as_mut() {
                                    for row in tb.rows {
                                        for c in row {
                                            pc.paras.extend(c.paras);
                                        }
                                    }
                                }
                            }
                            None => doc.blocks.push(Block::Table(tb.rows)),
                        }
                    }
                }
                _ => {}
            },
            Tok::Text(s) => {
                if in_t {
                    let txt = decode_entities(s);
                    push_text(&mut para, &run, &txt);
                }
            }
        }
    }
    doc
}

fn push_text(para: &mut Option<ParaBuilder>, run: &Option<(Option<String>, Fmt)>, txt: &str) {
    if let (Some(pb), Some((rs, f))) = (para.as_mut(), run.as_ref()) {
        pb.runs.push((rs.clone(), *f, RawRun::Text(txt.to_string())));
    }
}

fn finish_para(
    para: &mut Option<ParaBuilder>,
    tables: &mut [TableBuilder],
    doc: &mut DocModel,
    st: &DocStyles,
    num: &Numbering,
    counters: &mut HashMap<String, [u32; 9]>,
) {
    let Some(pb) = para.take() else {
        return;
    };
    let page_break = pb.page_break;
    let p = resolve_para(pb, st, num, counters);
    if let Some(tb) = tables.last_mut() {
        if let Some(c) = tb.cell.as_mut() {
            c.paras.push(p);
            return;
        }
    }
    doc.blocks.push(Block::Para(p));
    if page_break {
        doc.blocks.push(Block::PageBreak);
    }
}

// ===========================================================================
// EXCEL (.xlsx)
// ===========================================================================

pub const MAX_ROWS: usize = 300;
pub const MAX_COLS: usize = 40;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Border {
    pub width: f32,
    pub color: Rgb,
}

impl Default for Rgb {
    fn default() -> Self {
        Rgb::BLACK
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct XStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub size: f32,
    pub color: Option<Rgb>,
    pub font: FontKind,
    pub fill: Option<Rgb>,
    pub halign: Option<HAlign>,
    pub valign: VAlign,
    pub wrap: bool,
    /// gauche, droite, haut, bas
    pub border: [Option<Border>; 4],
    pub num_fmt: u32,
}

#[derive(Clone, Debug, Default)]
struct XFont {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    size: f32,
    color: Option<Rgb>,
    font: FontKind,
}

#[derive(Debug, Default)]
pub struct XStyles {
    num_fmts: HashMap<u32, String>,
    fonts: Vec<XFont>,
    fills: Vec<Option<Rgb>>,
    borders: Vec<[Option<Border>; 4]>,
    xfs: Vec<XStyle>,
}

/// Couleurs du thème Office par défaut (ordre des index d'Excel).
pub fn default_theme() -> Vec<Rgb> {
    ["FFFFFF", "000000", "E7E6E6", "44546A", "4472C4", "ED7D31", "A5A5A5", "FFC000", "5B9BD5", "70AD47"]
        .iter()
        .filter_map(|h| Rgb::from_hex(h))
        .collect()
}

/// Lit les couleurs de xl/theme/theme1.xml
pub fn parse_theme(xml: &str) -> Vec<Rgb> {
    let order = ["a:lt1", "a:dk1", "a:lt2", "a:dk2", "a:accent1", "a:accent2", "a:accent3", "a:accent4", "a:accent5", "a:accent6"];
    let mut out = default_theme();
    let mut slot: Option<usize> = None;
    for t in tokenize(xml) {
        if let Tok::Open { name, attrs, .. } = t {
            if let Some(i) = order.iter().position(|o| *o == name) {
                slot = Some(i);
            } else if let Some(i) = slot {
                let c = match name {
                    "a:srgbClr" => attr(attrs, "val").and_then(Rgb::from_hex),
                    "a:sysClr" => attr(attrs, "lastClr").and_then(Rgb::from_hex),
                    _ => None,
                };
                if let Some(c) = c {
                    out[i] = c;
                    slot = None;
                }
            }
        }
    }
    out
}

fn indexed_color(i: u32) -> Option<Rgb> {
    let hex = match i {
        0 | 8 => "000000",
        1 | 9 => "FFFFFF",
        2 | 10 => "FF0000",
        3 | 11 => "00FF00",
        4 | 12 => "0000FF",
        5 | 13 => "FFFF00",
        6 | 14 => "FF00FF",
        7 | 15 => "00FFFF",
        16 => "800000",
        17 => "008000",
        18 => "000080",
        19 => "808000",
        20 => "800080",
        21 => "008080",
        22 => "C0C0C0",
        23 => "808080",
        _ => return None,
    };
    Rgb::from_hex(hex)
}

fn xcolor(attrs: &str, theme: &[Rgb]) -> Option<Rgb> {
    let base = if let Some(rgb) = attr(attrs, "rgb") {
        Rgb::from_hex(rgb)
    } else if let Some(t) = attr(attrs, "theme").and_then(|v| v.parse::<usize>().ok()) {
        theme.get(t).copied()
    } else if let Some(i) = attr(attrs, "indexed").and_then(|v| v.parse::<u32>().ok()) {
        indexed_color(i)
    } else {
        None
    }?;
    Some(match attr_f(attrs, "tint") {
        Some(t) if t != 0.0 => base.tint(t),
        _ => base,
    })
}

fn border_width(style: &str) -> f32 {
    match style {
        "medium" | "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => 2.0,
        "thick" | "double" => 3.0,
        _ => 1.0,
    }
}

impl XStyles {
    pub fn parse(xml: &str, theme: &[Rgb]) -> Self {
        let mut s = XStyles::default();
        #[derive(PartialEq, Clone, Copy)]
        enum Sec {
            None,
            Fonts,
            Fills,
            Borders,
            Xfs,
            Other,
        }
        let mut sec = Sec::None;
        let mut font = XFont::default();
        let mut fill: Option<Rgb> = None;
        let mut solid = false;
        let mut border: [Option<Border>; 4] = Default::default();
        let mut side: Option<(usize, f32)> = None;
        let mut in_xf = false;

        for t in tokenize(xml) {
            match t {
                Tok::Open { name, attrs, empty } => match (sec, name) {
                    (_, "numFmt") => {
                        if let (Some(id), Some(code)) = (attr(attrs, "numFmtId"), attr(attrs, "formatCode")) {
                            if let Ok(id) = id.parse() {
                                s.num_fmts.insert(id, decode_entities(code));
                            }
                        }
                    }
                    (_, "fonts") => sec = Sec::Fonts,
                    (_, "fills") => sec = Sec::Fills,
                    (_, "borders") => sec = Sec::Borders,
                    (_, "cellXfs") => sec = Sec::Xfs,
                    (_, "cellStyleXfs") | (_, "cellStyles") | (_, "dxfs") => sec = Sec::Other,

                    (Sec::Fonts, "font") => {
                        font = XFont { size: 11.0, ..Default::default() };
                        if empty {
                            s.fonts.push(font.clone());
                        }
                    }
                    (Sec::Fonts, "b") => font.bold = on_off_x(attrs),
                    (Sec::Fonts, "i") => font.italic = on_off_x(attrs),
                    (Sec::Fonts, "u") => font.underline = attr(attrs, "val") != Some("none"),
                    (Sec::Fonts, "strike") => font.strike = on_off_x(attrs),
                    (Sec::Fonts, "sz") => font.size = attr_f(attrs, "val").unwrap_or(11.0) as f32,
                    (Sec::Fonts, "color") => font.color = xcolor(attrs, theme),
                    (Sec::Fonts, "name") => font.font = classify_font(attr(attrs, "val").unwrap_or("")),

                    (Sec::Fills, "fill") => {
                        fill = None;
                        solid = false;
                        if empty {
                            s.fills.push(None);
                        }
                    }
                    (Sec::Fills, "patternFill") => {
                        solid = matches!(attr(attrs, "patternType"), Some(p) if p != "none");
                    }
                    (Sec::Fills, "fgColor") => {
                        if solid {
                            fill = xcolor(attrs, theme);
                        }
                    }
                    (Sec::Fills, "stop") => {}
                    (Sec::Fills, "color") => {
                        // Dégradé : on prend la première couleur
                        if fill.is_none() {
                            fill = xcolor(attrs, theme);
                        }
                    }

                    (Sec::Borders, "border") => {
                        border = Default::default();
                        if empty {
                            s.borders.push(border);
                        }
                    }
                    (Sec::Borders, side_name @ ("left" | "right" | "top" | "bottom" | "start" | "end")) => {
                        let idx = match side_name {
                            "left" | "start" => 0,
                            "right" | "end" => 1,
                            "top" => 2,
                            _ => 3,
                        };
                        match attr(attrs, "style") {
                            Some(st) if st != "none" => {
                                let w = border_width(st);
                                border[idx] = Some(Border { width: w, color: Rgb::BLACK });
                                side = if empty { None } else { Some((idx, w)) };
                            }
                            _ => side = None,
                        }
                    }
                    (Sec::Borders, "color") => {
                        if let Some((idx, w)) = side {
                            border[idx] = Some(Border { width: w, color: xcolor(attrs, theme).unwrap_or(Rgb::BLACK) });
                        }
                    }

                    (Sec::Xfs, "xf") => {
                        let get = |k: &str| attr(attrs, k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
                        let f = s.fonts.get(get("fontId")).cloned().unwrap_or(XFont { size: 11.0, ..Default::default() });
                        let x = XStyle {
                            bold: f.bold,
                            italic: f.italic,
                            underline: f.underline,
                            strike: f.strike,
                            size: f.size,
                            color: f.color,
                            font: f.font,
                            fill: s.fills.get(get("fillId")).copied().flatten(),
                            border: s.borders.get(get("borderId")).copied().unwrap_or_default(),
                            num_fmt: get("numFmtId") as u32,
                            ..Default::default()
                        };
                        s.xfs.push(x);
                        in_xf = !empty;
                    }
                    (Sec::Xfs, "alignment") => {
                        if in_xf {
                            if let Some(x) = s.xfs.last_mut() {
                                x.halign = match attr(attrs, "horizontal") {
                                    Some("center") | Some("centerContinuous") => Some(HAlign::Center),
                                    Some("right") => Some(HAlign::Right),
                                    Some("left") | Some("justify") | Some("fill") | Some("distributed") => Some(HAlign::Left),
                                    _ => None,
                                };
                                x.valign = match attr(attrs, "vertical") {
                                    Some("top") => VAlign::Top,
                                    Some("center") | Some("justify") | Some("distributed") => VAlign::Center,
                                    _ => VAlign::Bottom,
                                };
                                x.wrap = matches!(attr(attrs, "wrapText"), Some("1") | Some("true"));
                            }
                        }
                    }
                    _ => {}
                },
                Tok::Close(name) => match (sec, name) {
                    (Sec::Fonts, "font") => s.fonts.push(font.clone()),
                    (Sec::Fills, "fill") => s.fills.push(fill),
                    (Sec::Borders, "border") => s.borders.push(border),
                    (Sec::Borders, "left" | "right" | "top" | "bottom" | "start" | "end") => side = None,
                    (Sec::Xfs, "xf") => in_xf = false,
                    (_, "fonts" | "fills" | "borders" | "cellXfs" | "cellStyleXfs" | "cellStyles" | "dxfs") => {
                        sec = Sec::None
                    }
                    _ => {}
                },
                Tok::Text(_) => {}
            }
        }
        s
    }

    fn style(&self, idx: usize) -> XStyle {
        self.xfs.get(idx).cloned().unwrap_or(XStyle { size: 11.0, ..Default::default() })
    }

    fn code(&self, id: u32) -> Option<String> {
        self.num_fmts.get(&id).cloned().or_else(|| builtin_format(id).map(String::from))
    }
}

fn on_off_x(attrs: &str) -> bool {
    !matches!(attr(attrs, "val"), Some("0") | Some("false"))
}

pub fn parse_shared_strings(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    let mut in_t = false;
    let mut skip = 0usize;
    for t in tokenize(xml) {
        match t {
            Tok::Open { name, empty, .. } => match name {
                "si" => cur = Some(String::new()),
                "t" => in_t = !empty,
                "rPh" | "phoneticPr" if !empty => skip += 1,
                _ => {}
            },
            Tok::Close(name) => match name {
                "si" => {
                    if let Some(s) = cur.take() {
                        out.push(s);
                    }
                }
                "t" => in_t = false,
                "rPh" | "phoneticPr" => skip = skip.saturating_sub(1),
                _ => {}
            },
            Tok::Text(s) => {
                if in_t && skip == 0 {
                    if let Some(c) = &mut cur {
                        c.push_str(&decode_entities(s));
                    }
                }
            }
        }
    }
    out
}

/// Feuilles du classeur : (nom, chemin dans l'archive)
pub fn parse_workbook(workbook_xml: &str, rels_xml: &str) -> Vec<(String, String)> {
    let rels = parse_rels(rels_xml);
    let mut out = Vec::new();
    for t in tokenize(workbook_xml) {
        if let Tok::Open { name: "sheet", attrs, .. } = t {
            let nm = decode_entities(attr(attrs, "name").unwrap_or(t!("Feuille")));
            if let Some(target) = attr(attrs, "r:id").and_then(|id| rels.get(id)) {
                out.push((nm, resolve_target("xl/", target)));
            }
        }
    }
    out
}

/// Genre de valeur : texte, nombre, booléen ou erreur
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XKind {
    Text,
    Number,
    Other,
}

#[derive(Clone, Debug)]
pub struct XCell {
    pub r: usize,
    pub c: usize,
    pub text: String,
    pub kind: XKind,
    pub st: XStyle,
}

#[derive(Clone, Debug)]
pub struct SheetModel {
    pub names: Vec<String>,
    pub current: usize,
    /// Largeur des colonnes en caractères Excel, hauteur des lignes en points
    pub col_w: HashMap<usize, f32>,
    pub row_h: HashMap<usize, f32>,
    pub hidden_cols: Vec<usize>,
    pub hidden_rows: Vec<usize>,
    pub default_col_w: f32,
    pub default_row_h: f32,
    pub cells: Vec<XCell>,
    /// (ligne début, colonne début, ligne fin, colonne fin), inclusifs
    pub merges: Vec<[usize; 4]>,
    pub nrows: usize,
    pub ncols: usize,
    pub truncated: bool,
}

/// "AB12" -> (11, 27) en index 0
pub fn cell_ref(r: &str) -> Option<(usize, usize)> {
    let letters: String = r.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits = &r[letters.len()..];
    if letters.is_empty() {
        return None;
    }
    let mut col = 0usize;
    for c in letters.chars() {
        col = col * 26 + (c.to_ascii_uppercase() as usize - 'A' as usize + 1);
    }
    let row: usize = digits.parse().ok()?;
    Some((row.checked_sub(1)?, col - 1))
}

pub fn parse_sheet(xml: &str, styles: &XStyles, shared: &[String], names: Vec<String>, current: usize) -> SheetModel {
    let mut sh = SheetModel {
        names,
        current,
        col_w: HashMap::new(),
        row_h: HashMap::new(),
        hidden_cols: Vec::new(),
        hidden_rows: Vec::new(),
        default_col_w: 8.43,
        default_row_h: 15.0,
        cells: Vec::new(),
        merges: Vec::new(),
        nrows: 0,
        ncols: 0,
        truncated: false,
    };
    // Cellule en cours : (ligne, colonne, type, style, valeur)
    let mut cur: Option<(usize, usize, String, usize, String)> = None;
    let mut row_idx = 0usize;
    let mut next_col = 0usize;
    let (mut in_v, mut in_t) = (false, false);

    for t in tokenize(xml) {
        match t {
            Tok::Open { name, attrs, empty } => match name {
                "sheetFormatPr" => {
                    if let Some(w) = attr_f(attrs, "defaultColWidth") {
                        sh.default_col_w = w as f32;
                    } else if let Some(w) = attr_f(attrs, "baseColWidth") {
                        sh.default_col_w = w as f32 + 0.71;
                    }
                    if let Some(h) = attr_f(attrs, "defaultRowHeight") {
                        sh.default_row_h = h as f32;
                    }
                }
                "col" => {
                    let min = attr_f(attrs, "min").unwrap_or(1.0) as usize;
                    let max = (attr_f(attrs, "max").unwrap_or(min as f64) as usize).min(MAX_COLS);
                    let hidden = matches!(attr(attrs, "hidden"), Some("1") | Some("true"));
                    for c in min.max(1)..=max {
                        if let Some(w) = attr_f(attrs, "width") {
                            sh.col_w.insert(c - 1, w as f32);
                        }
                        if hidden {
                            sh.hidden_cols.push(c - 1);
                        }
                    }
                }
                "row" => {
                    row_idx = attr_f(attrs, "r").map(|v| v as usize - 1).unwrap_or(row_idx + 1);
                    next_col = 0;
                    if let Some(h) = attr_f(attrs, "ht") {
                        sh.row_h.insert(row_idx, h as f32);
                    }
                    if matches!(attr(attrs, "hidden"), Some("1") | Some("true")) {
                        sh.hidden_rows.push(row_idx);
                    }
                }
                "c" => {
                    let (r, c) = attr(attrs, "r").and_then(cell_ref).unwrap_or((row_idx, next_col));
                    next_col = c + 1;
                    let kind = attr(attrs, "t").unwrap_or("n").to_string();
                    let s = attr(attrs, "s").and_then(|v| v.parse().ok()).unwrap_or(0);
                    cur = Some((r, c, kind, s, String::new()));
                    if empty {
                        finish_cell(&mut sh, cur.take(), styles, shared);
                    }
                }
                "v" => in_v = !empty,
                "t" => in_t = !empty,
                "mergeCell" => {
                    if let Some(rf) = attr(attrs, "ref") {
                        let mut it = rf.split(':');
                        if let (Some(a), Some(b)) = (it.next().and_then(cell_ref), it.next().and_then(cell_ref)) {
                            sh.merges.push([a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)]);
                        }
                    }
                }
                _ => {}
            },
            Tok::Close(name) => match name {
                "v" => in_v = false,
                "t" => in_t = false,
                "c" => finish_cell(&mut sh, cur.take(), styles, shared),
                _ => {}
            },
            Tok::Text(s) => {
                if in_v || in_t {
                    if let Some(c) = &mut cur {
                        c.4.push_str(&decode_entities(s));
                    }
                }
            }
        }
    }
    sh
}

fn finish_cell(sh: &mut SheetModel, cur: Option<(usize, usize, String, usize, String)>, styles: &XStyles, shared: &[String]) {
    let Some((r, c, kind, s, raw)) = cur else {
        return;
    };
    if r >= MAX_ROWS || c >= MAX_COLS {
        sh.truncated = true;
        return;
    }
    let st = styles.style(s);
    let (text, k) = match kind.as_str() {
        "s" => (
            raw.trim().parse::<usize>().ok().and_then(|i| shared.get(i).cloned()).unwrap_or_default(),
            XKind::Text,
        ),
        "str" | "inlineStr" => (raw, XKind::Text),
        "b" => ((if raw.trim() == "1" { t!("VRAI") } else { t!("FAUX") }).to_string(), XKind::Other),
        "e" => (raw, XKind::Other),
        _ => match raw.trim().parse::<f64>() {
            Ok(v) => {
                let code = styles.code(st.num_fmt);
                if code.as_deref() == Some("@") {
                    (raw, XKind::Text)
                } else {
                    (format_number(v, code.as_deref()), XKind::Number)
                }
            }
            Err(_) => (raw, XKind::Text),
        },
    };
    let styled = st.fill.is_some() || st.border.iter().any(|b| b.is_some());
    if text.is_empty() && !styled {
        return;
    }
    sh.nrows = sh.nrows.max(r + 1);
    sh.ncols = sh.ncols.max(c + 1);
    sh.cells.push(XCell { r, c, text, kind: k, st });
}

// ---------------------------------------------------------------------------
// Formats de nombres (affichage à la suisse : 1'234.50, dates jj.mm.aaaa)
// ---------------------------------------------------------------------------

pub fn builtin_format(id: u32) -> Option<&'static str> {
    Some(match id {
        0 => "General",
        1 => "0",
        2 => "0.00",
        3 => "#,##0",
        4 => "#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 | 13 => "# ?/?",
        14..=17 => "dd.mm.yyyy",
        18..=21 => "hh:mm",
        22 => "dd.mm.yyyy hh:mm",
        37 | 38 => "#,##0",
        39 | 40 => "#,##0.00",
        45..=47 => "mm:ss",
        48 => "##0.0E+0",
        49 => "@",
        _ => return None,
    })
}

fn general(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    if v.abs() >= 1e11 || (v.abs() < 1e-9 && v != 0.0) {
        return format!("{:.5E}", v);
    }
    let s = format!("{:.10}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    // Excel affiche au plus 11 caractères environ
    if s.len() > 11 {
        let int_len = s.find('.').unwrap_or(s.len());
        let dec = 10usize.saturating_sub(int_len);
        let r = format!("{:.*}", dec, v);
        return r.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    s.to_string()
}

fn group_thousands(int: &str) -> String {
    let mut out = String::new();
    let n = int.len();
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (n - i) % 3 == 0 {
            out.push('\'');
        }
        out.push(ch);
    }
    out
}

/// Jour civil depuis un nombre de jours depuis le 1.1.1970 (algorithme de H. Hinnant).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn excel_date(v: f64, with_date: bool, with_time: bool, seconds: bool) -> String {
    // Le jour 0 d'Excel correspond au 30.12.1899 ; 25569 = 1.1.1970
    let days = v.floor() as i64 - 25569;
    let secs = ((v - v.floor()) * 86400.0).round() as i64;
    let (y, m, d) = civil_from_days(days + secs / 86400);
    let secs = secs % 86400;
    let mut out = String::new();
    if with_date {
        out.push_str(&format!("{:02}.{:02}.{}", d, m, y));
    }
    if with_time {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&format!("{:02}:{:02}", secs / 3600, (secs % 3600) / 60));
        if seconds {
            out.push_str(&format!(":{:02}", secs % 60));
        }
    }
    out
}

pub fn format_number(v: f64, code: Option<&str>) -> String {
    let Some(code) = code else {
        return general(v);
    };
    let sections: Vec<&str> = code.split(';').collect();
    let (section, neg_section) = if v < 0.0 && sections.len() > 1 {
        (sections[1], true)
    } else if v == 0.0 && sections.len() > 2 {
        (sections[2], false)
    } else {
        (sections[0], false)
    };
    if section.eq_ignore_ascii_case("general") || section.is_empty() {
        return general(v);
    }

    // Sépare littéraux et symboles de format
    let mut prefix = String::new();
    let mut suffix = String::new();
    let mut numeric = String::new();
    let mut date_chars = String::new();
    let mut chars = section.chars().peekable();
    let mut seen_num = false;
    while let Some(ch) = chars.next() {
        let lit: Option<String> = match ch {
            '"' => {
                let mut s = String::new();
                for c in chars.by_ref() {
                    if c == '"' {
                        break;
                    }
                    s.push(c);
                }
                Some(s)
            }
            '[' => {
                let mut s = String::new();
                for c in chars.by_ref() {
                    if c == ']' {
                        break;
                    }
                    s.push(c);
                }
                // [$CHF-100c] -> "CHF" ; [Red], [h] etc. ignorés
                if let Some(cur) = s.strip_prefix('$') {
                    Some(cur.split('-').next().unwrap_or("").to_string())
                } else {
                    if s.to_lowercase().starts_with('h') {
                        date_chars.push('h');
                    }
                    None
                }
            }
            '\\' => chars.next().map(|c| c.to_string()),
            '_' => {
                chars.next();
                Some(" ".into())
            }
            '*' => {
                chars.next();
                None
            }
            '0' | '#' | '?' | '.' | ',' | '%' | 'E' | 'e' | '+' if !(ch == '+' && !numeric.contains(['E', 'e'])) => {
                numeric.push(ch);
                seen_num = true;
                None
            }
            'y' | 'Y' | 'm' | 'M' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' => {
                date_chars.push(ch.to_ascii_lowercase());
                seen_num = true;
                None
            }
            '@' => return general(v),
            c => Some(c.to_string()),
        };
        if let Some(l) = lit {
            if seen_num {
                suffix.push_str(&l);
            } else {
                prefix.push_str(&l);
            }
        }
    }

    if !date_chars.is_empty() && !numeric.contains('0') && !numeric.contains('#') {
        let has_date = date_chars.contains('y') || date_chars.contains('d') || (date_chars.contains('m') && !date_chars.contains('h'));
        let has_time = date_chars.contains('h') || date_chars.contains('s');
        return excel_date(v, has_date, has_time, date_chars.contains('s'));
    }

    let percent = numeric.contains('%');
    let val = if percent { v * 100.0 } else { v };
    let val = if neg_section { val.abs() } else { val };
    if numeric.contains('E') || numeric.contains('e') {
        let dec = numeric.split('.').nth(1).map(|d| d.chars().take_while(|c| *c == '0' || *c == '#').count()).unwrap_or(0);
        return format!("{}{:.*E}{}", prefix, dec, val, suffix);
    }
    let decimals = numeric
        .split('.')
        .nth(1)
        .map(|d| d.chars().filter(|c| matches!(c, '0' | '#' | '?')).count())
        .unwrap_or(0);
    let thousands = numeric.split('.').next().unwrap_or("").contains(',');
    let s = format!("{:.*}", decimals, val.abs());
    let (int, dec) = match s.find('.') {
        Some(i) => (&s[..i], &s[i..]),
        None => (&s[..], ""),
    };
    let int = if thousands { group_thousands(int) } else { int.to_string() };
    let sign = if val < 0.0 && s.chars().any(|c| c.is_ascii_digit() && c != '0') { "-" } else { "" };
    format!("{}{}{}{}{}{}", sign, prefix, int, dec, if percent { "%" } else { "" }, suffix)
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_tokens() {
        let t = tokenize(r#"<?xml version="1.0"?><a x="1>2"><b/>txt &amp; co<!-- c --></a>"#);
        assert_eq!(t[0], Tok::Open { name: "a", attrs: r#" x="1>2""#, empty: false });
        assert_eq!(t[1], Tok::Open { name: "b", attrs: "", empty: true });
        assert_eq!(t[2], Tok::Text("txt &amp; co"));
        assert_eq!(t[3], Tok::Close("a"));
        assert_eq!(attr(" w:val=\"12\"\n w:x='3'", "w:x"), Some("3"));
        assert_eq!(attr(" ww:val=\"1\" w:val=\"2\"", "w:val"), Some("2"));
    }

    #[test]
    fn nombres() {
        assert_eq!(format_number(1234.5, Some("#,##0.00")), "1'234.50");
        assert_eq!(format_number(0.256, Some("0.0%")), "25.6%");
        assert_eq!(format_number(5.5, None), "5.5");
        assert_eq!(format_number(12.0, Some("General")), "12");
        assert_eq!(format_number(45000.0, Some("dd.mm.yyyy")), "15.03.2023");
        assert_eq!(format_number(45000.5, Some("dd/mm/yyyy hh:mm")), "15.03.2023 12:00");
        assert_eq!(format_number(99.9, Some("#,##0.00 \"CHF\"")), "99.90 CHF");
        assert_eq!(format_number(-3.0, Some("0.0")), "-3.0");
        assert_eq!(format_number(1.0 / 3.0, None), "0.333333333");
    }

    #[test]
    fn refs() {
        assert_eq!(cell_ref("A1"), Some((0, 0)));
        assert_eq!(cell_ref("AB12"), Some((11, 27)));
        assert_eq!(resolve_target("word/", "media/image1.png"), "word/media/image1.png");
        assert_eq!(resolve_target("xl/", "/xl/worksheets/sheet2.xml"), "xl/worksheets/sheet2.xml");
        assert_eq!(resolve_target("word/", "../media/a.png"), "media/a.png");
    }

    #[test]
    fn listes() {
        assert_eq!(letters(1), "A");
        assert_eq!(letters(28), "AB");
        assert_eq!(roman(14), "XIV");
    }

    const STYLES: &str = r#"<w:styles xmlns:w="x">
      <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault>
      <w:pPrDefault><w:pPr><w:spacing w:after="160"/></w:pPr></w:pPrDefault></w:docDefaults>
      <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
      <w:style w:type="paragraph" w:styleId="Titre1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/>
        <w:pPr><w:spacing w:before="240"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/><w:color w:val="2F5496"/></w:rPr></w:style>
    </w:styles>"#;

    const NUMBERING: &str = r#"<w:numbering xmlns:w="x">
      <w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
      <w:lvl w:ilvl="1"><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/></w:lvl></w:abstractNum>
      <w:num w:numId="3"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#;

    #[test]
    fn document_word() {
        let xml = r#"<w:document xmlns:w="x"><w:body>
          <w:p><w:pPr><w:pStyle w:val="Titre1"/></w:pPr><w:r><w:t>Consignes</w:t></w:r></w:p>
          <w:p><w:pPr><w:jc w:val="center"/></w:pPr>
            <w:r><w:t xml:space="preserve">Texte </w:t></w:r>
            <w:r><w:rPr><w:b/><w:i/><w:color w:val="FF0000"/></w:rPr><w:t>important</w:t></w:r>
            <w:r><w:rPr><w:b w:val="0"/></w:rPr><w:t> &amp; fin</w:t></w:r></w:p>
          <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>Un</w:t></w:r></w:p>
          <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>Deux</w:t></w:r></w:p>
          <w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>Sous</w:t><w:br w:type="page"/></w:r></w:p>
          <w:tbl><w:tr><w:tc><w:tcPr><w:gridSpan w:val="2"/><w:shd w:fill="D9E2F3"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc></w:tr>
            <w:tr><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
          <w:p><w:r><w:drawing><wp:inline><wp:extent cx="1270000" cy="635000"/><a:graphic><a:blip r:embed="rId7"/></a:graphic></wp:inline></w:drawing></w:r></w:p>
          <w:p><w:r><mc:AlternateContent><mc:Choice/><mc:Fallback><w:pict><w:txbxContent><w:p><w:r><w:t>caché</w:t></w:r></w:p></w:txbxContent></w:pict></mc:Fallback></mc:AlternateContent><w:t>visible</w:t></w:r></w:p>
          <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:left="1417" w:right="1134" w:top="1417"/></w:sectPr>
        </w:body></w:document>"#;
        let st = DocStyles::parse(STYLES);
        let num = Numbering::parse(NUMBERING);
        let d = parse_document(xml, &st, &num);

        let paras: Vec<&Para> = d.blocks.iter().filter_map(|b| if let Block::Para(p) = b { Some(p) } else { None }).collect();
        let h = paras[0];
        assert_eq!(h.heading, Some(1));
        assert_eq!(h.before, 12.0);
        match &h.runs[0] {
            Run::Text { f, .. } => {
                assert!(f.bold);
                assert_eq!(f.size, 16.0);
                assert_eq!(f.color, Rgb(0x2f, 0x54, 0x96));
            }
            _ => panic!(),
        }
        let p = paras[1];
        assert_eq!(p.align, HAlign::Center);
        assert_eq!(p.after, 8.0);
        assert_eq!(p.runs.len(), 3);
        match &p.runs[1] {
            Run::Text { text, f } => {
                assert_eq!(text, "important");
                assert!(f.bold && f.italic);
                assert_eq!(f.color, Rgb(255, 0, 0));
                assert_eq!(f.size, 11.0);
            }
            _ => panic!(),
        }
        assert_eq!(p.plain(), "Texte important & fin");
        assert_eq!(paras[2].plain(), "1.  Un");
        assert_eq!(paras[3].plain(), "2.  Deux");
        assert_eq!(paras[4].plain(), "a)  Sous");
        assert!(matches!(d.blocks[5], Block::PageBreak));
        match &d.blocks[6] {
            Block::Table(rows) => {
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0][0].span, 2);
                assert_eq!(rows[0][0].fill, Rgb::from_hex("D9E2F3"));
                assert_eq!(rows[1][1].paras[0].plain(), "C");
            }
            _ => panic!("tableau attendu"),
        }
        assert_eq!(d.image_ids(), vec!["rId7".to_string()]);
        match &paras[5].runs[0] {
            Run::Image { w, h, .. } => {
                assert_eq!(*w, 100.0);
                assert_eq!(*h, 50.0);
            }
            _ => panic!(),
        }
        assert_eq!(paras[6].plain(), "visible");
        assert!((d.page_w - 595.3).abs() < 0.1);
        assert!((d.margin_l - 70.85).abs() < 0.1);
    }

    #[test]
    fn classeur_excel() {
        let styles = r##"<styleSheet>
          <numFmts count="1"><numFmt numFmtId="164" formatCode="#,##0.00&quot; CHF&quot;"/></numFmts>
          <fonts count="2"><font><sz val="11"/><name val="Calibri"/></font>
            <font><b/><sz val="14"/><color theme="4"/><name val="Calibri"/></font></fonts>
          <fills count="3"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill>
            <fill><patternFill patternType="solid"><fgColor rgb="FFFFFF00"/><bgColor indexed="64"/></patternFill></fill></fills>
          <borders count="2"><border><left/><right/><top/><bottom/></border>
            <border><left style="thin"><color indexed="64"/></left><right/><top/><bottom style="medium"><color rgb="FFFF0000"/></bottom></border></borders>
          <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
          <cellXfs count="3"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/>
            <xf numFmtId="0" fontId="1" fillId="2" borderId="1" applyFont="1"><alignment horizontal="center" wrapText="1"/></xf>
            <xf numFmtId="164" fontId="0" fillId="0" borderId="0"/></cellXfs>
        </styleSheet>"##;
        let theme = default_theme();
        let st = XStyles::parse(styles, &theme);
        assert_eq!(st.xfs.len(), 3);
        let shared = parse_shared_strings(r#"<sst><si><t>Nom</t></si><si><r><rPr><b/></rPr><t>Rich</t></r><r><t>e</t></r><rPh><t>x</t></rPh></si></sst>"#);
        assert_eq!(shared, vec!["Nom".to_string(), "Riche".to_string()]);
        let sheet = r#"<worksheet><sheetFormatPr defaultRowHeight="15"/>
          <cols><col min="1" max="2" width="20.5" customWidth="1"/></cols>
          <sheetData><row r="1" ht="24" customHeight="1"><c r="A1" s="1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
          <row r="2"><c r="A2" s="2"><v>1234.5</v></c><c r="C2" t="b"><v>1</v></c><c r="D2" t="str"><f>A1</f><v>Nom</v></c></row></sheetData>
          <mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#;
        let m = parse_sheet(sheet, &st, &shared, vec!["Notes".into()], 0);
        assert_eq!(m.nrows, 2);
        assert_eq!(m.ncols, 4);
        assert_eq!(m.col_w.get(&1), Some(&20.5));
        assert_eq!(m.row_h.get(&0), Some(&24.0));
        assert_eq!(m.merges, vec![[0, 0, 0, 1]]);
        let a1 = &m.cells[0];
        assert_eq!(a1.text, "Nom");
        assert!(a1.st.bold);
        assert_eq!(a1.st.size, 14.0);
        assert_eq!(a1.st.color, Some(Rgb(0x44, 0x72, 0xC4)));
        assert_eq!(a1.st.fill, Some(Rgb(255, 255, 0)));
        assert_eq!(a1.st.halign, Some(HAlign::Center));
        assert!(a1.st.wrap);
        assert_eq!(a1.st.border[0].map(|b| b.width), Some(1.0));
        assert_eq!(a1.st.border[3], Some(Border { width: 2.0, color: Rgb(255, 0, 0) }));
        let a2 = m.cells.iter().find(|c| c.r == 1 && c.c == 0).unwrap();
        assert_eq!(a2.text, "1'234.50 CHF");
        assert_eq!(a2.kind, XKind::Number);
        let c2 = m.cells.iter().find(|c| c.r == 1 && c.c == 2).unwrap();
        assert_eq!(c2.text, "VRAI");
        let d2 = m.cells.iter().find(|c| c.r == 1 && c.c == 3).unwrap();
        assert_eq!(d2.text, "Nom");
    }

    #[test]
    fn workbook() {
        let wb = r#"<workbook><sheets><sheet name="Notes &amp; moyennes" sheetId="1" r:id="rId1"/><sheet name="B" sheetId="2" r:id="rId2"/></sheets></workbook>"#;
        let rels = r#"<Relationships><Relationship Id="rId1" Type="x" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="/xl/worksheets/sheet2.xml" Type="y"/></Relationships>"#;
        let s = parse_workbook(wb, rels);
        assert_eq!(s[0], ("Notes & moyennes".to_string(), "xl/worksheets/sheet1.xml".to_string()));
        assert_eq!(s[1].1, "xl/worksheets/sheet2.xml");
    }
}
