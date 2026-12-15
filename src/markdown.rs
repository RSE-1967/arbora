//! Aperçu des fichiers Markdown (.md) : analyse simple et rendu avec egui.
//!
//! Couvre ce qu'on trouve dans les notes et les README : titres, paragraphes, gras,
//! italique, barré, code en ligne et blocs de code, citations, listes à puces,
//! numérotées et cases à cocher, tableaux, liens, images (leur texte), traits de
//! séparation et en-tête YAML. Pas de HTML : il est montré tel quel.
//!
//! L'analyse (`parse`) ne dépend pas d'egui et est testée ; le rendu (`show`) est
//! à la fin du fichier.
//!
//! Arbora — créé par Roberto Segalla (RSE).

// ---------------------------------------------------------------- analyse

/// Un morceau de texte d'une ligne, avec sa mise en forme
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    /// Adresse d'un lien
    pub link: Option<String>,
}

pub type Inline = Vec<Span>;

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading(u8, Inline),
    Paragraph(Inline),
    /// Langue annoncée après ``` (peut être vide) et texte brut
    Code(String, String),
    Quote(Vec<Inline>),
    /// Éléments : (niveau d'indentation, numéro ou puce, case à cocher, texte)
    List(Vec<Item>),
    Table(Vec<Inline>, Vec<Vec<Inline>>),
    Rule,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub level: usize,
    /// Numéro (« 3. ») ou None pour une puce
    pub number: Option<String>,
    /// Case à cocher : Some(true) cochée, Some(false) vide
    pub task: Option<bool>,
    pub text: Inline,
}

/// Élément de liste : (indentation, numéro, reste de la ligne)
fn list_item(line: &str) -> Option<(usize, Option<String>, &str)> {
    let indent = line.len() - line.trim_start().len();
    let t = line.trim_start();
    for b in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(b) {
            return Some((indent, None, rest));
        }
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits < 10 {
        let rest = &t[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((indent, Some(format!("{}.", &t[..digits])), r));
        }
    }
    None
}

fn is_rule(t: &str) -> bool {
    let s: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    s.len() >= 3 && (s.chars().all(|c| c == '-') || s.chars().all(|c| c == '*') || s.chars().all(|c| c == '_'))
}

fn heading(t: &str) -> Option<(u8, &str)> {
    let n = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&n) {
        let rest = &t[n..];
        if rest.is_empty() || rest.starts_with(' ') {
            return Some((n as u8, rest.trim().trim_end_matches('#').trim_end()));
        }
    }
    None
}

/// Cellules d'une ligne de tableau « | a | b | »
fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = t.strip_suffix('|').unwrap_or(t);
    let mut v = Vec::new();
    let mut cur = String::new();
    let mut esc = false;
    for c in t.chars() {
        if esc {
            cur.push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == '|' {
            v.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    v.push(cur.trim().to_string());
    v
}

/// Ligne de séparation d'un tableau « |---|:--:| »
fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    t.contains('-') && t.contains('|') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

/// Découpe le texte en blocs
pub fn parse(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    // En-tête YAML (« --- » en première ligne) : montré comme du code
    if lines.first().map(|l| l.trim()) == Some("---") {
        if let Some(end) = lines.iter().skip(1).position(|l| l.trim() == "---" || l.trim() == "...") {
            blocks.push(Block::Code("yaml".into(), lines[1..=end].join("\n")));
            i = end + 2;
        }
    }
    let mut para: Vec<&str> = Vec::new();
    let flush = |para: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if !para.is_empty() {
            blocks.push(Block::Paragraph(inline(&para.join(" "))));
            para.clear();
        }
    };
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t.is_empty() {
            flush(&mut para, &mut blocks);
            i += 1;
            continue;
        }
        // Bloc de code ``` ou ~~~
        if t.starts_with("```") || t.starts_with("~~~") {
            flush(&mut para, &mut blocks);
            let fence = &t[..3];
            let lang = t[3..].trim().to_string();
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with(fence) {
                code.push(lines[i]);
                i += 1;
            }
            blocks.push(Block::Code(lang, code.join("\n")));
            i += 1;
            continue;
        }
        if let Some((level, title)) = heading(t) {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Heading(level, inline(title)));
            i += 1;
            continue;
        }
        // Titre souligné (« Titre » puis « ===== » ou « ----- »)
        if !para.is_empty() && para.len() == 1 && (t.chars().all(|c| c == '=') || (t.chars().all(|c| c == '-') && t.len() >= 2)) {
            let level = if t.starts_with('=') { 1 } else { 2 };
            let title = para.pop().unwrap_or_default();
            blocks.push(Block::Heading(level, inline(title.trim())));
            i += 1;
            continue;
        }
        if is_rule(t) {
            flush(&mut para, &mut blocks);
            blocks.push(Block::Rule);
            i += 1;
            continue;
        }
        if t.starts_with('>') {
            flush(&mut para, &mut blocks);
            let mut q = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                let l = lines[i].trim_start()[1..].trim();
                q.push(inline(l));
                i += 1;
            }
            blocks.push(Block::Quote(q));
            continue;
        }
        // Tableau : ligne d'en-tête suivie d'une ligne de séparation
        if t.contains('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]) {
            flush(&mut para, &mut blocks);
            let head: Vec<Inline> = cells(t).iter().map(|c| inline(c)).collect();
            let mut rows = Vec::new();
            i += 2;
            while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                rows.push(cells(lines[i]).iter().map(|c| inline(c)).collect());
                i += 1;
            }
            blocks.push(Block::Table(head, rows));
            continue;
        }
        if list_item(line).is_some() {
            flush(&mut para, &mut blocks);
            let mut items: Vec<Item> = Vec::new();
            while i < lines.len() {
                let l = lines[i];
                if let Some((indent, number, rest)) = list_item(l) {
                    let (task, rest) = if let Some(r) = rest.strip_prefix("[ ] ") {
                        (Some(false), r)
                    } else if let Some(r) = rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")) {
                        (Some(true), r)
                    } else {
                        (None, rest)
                    };
                    items.push(Item { level: indent / 2, number, task, text: inline(rest) });
                } else if !l.trim().is_empty() && l.starts_with(' ') && !items.is_empty() {
                    // Suite de l'élément précédent sur la ligne suivante
                    let last = items.last_mut().map(|it| &mut it.text);
                    if let Some(text) = last {
                        text.push(Span { text: " ".into(), ..Default::default() });
                        text.extend(inline(l.trim()));
                    }
                } else {
                    break;
                }
                i += 1;
            }
            blocks.push(Block::List(items));
            continue;
        }
        // Code indenté de 4 espaces (hors paragraphe en cours)
        if para.is_empty() && (line.starts_with("    ") || line.starts_with('\t')) {
            let mut code = Vec::new();
            while i < lines.len() && (lines[i].starts_with("    ") || lines[i].starts_with('\t') || lines[i].trim().is_empty()) {
                code.push(lines[i].strip_prefix("    ").or_else(|| lines[i].strip_prefix('\t')).unwrap_or(""));
                i += 1;
            }
            while code.last().is_some_and(|l| l.trim().is_empty()) {
                code.pop();
            }
            blocks.push(Block::Code(String::new(), code.join("\n")));
            continue;
        }
        para.push(t);
        i += 1;
    }
    flush(&mut para, &mut blocks);
    blocks
}

/// Fin du délimiteur fermant `pat` à partir de `from`, s'il existe
fn find_close(chars: &[char], from: usize, pat: &[char]) -> Option<usize> {
    if from >= chars.len() {
        return None;
    }
    (from..=chars.len().saturating_sub(pat.len())).find(|&j| chars[j..j + pat.len()] == *pat && j > from)
}

/// Mise en forme d'une ligne : gras, italique, barré, code, liens
pub fn inline(text: &str) -> Inline {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Inline = Vec::new();
    let mut cur = Span::default();
    let (mut bold, mut italic, mut strike) = (false, false, false);
    let push = |out: &mut Inline, cur: &mut Span| {
        if !cur.text.is_empty() {
            out.push(std::mem::take(cur));
        }
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // Caractère échappé
        if c == '\\' && i + 1 < chars.len() && chars[i + 1].is_ascii_punctuation() {
            cur.text.push(chars[i + 1]);
            i += 2;
            continue;
        }
        // Code en ligne
        if c == '`' {
            if let Some(end) = chars[i + 1..].iter().position(|&x| x == '`') {
                push(&mut out, &mut cur);
                let code: String = chars[i + 1..i + 1 + end].iter().collect();
                out.push(Span { text: code, code: true, bold, italic, strike, link: None });
                i += end + 2;
                continue;
            }
        }
        // Lien [texte](adresse) et image ![texte](adresse)
        let is_img = c == '!' && chars.get(i + 1) == Some(&'[');
        if c == '[' || is_img {
            let start = if is_img { i + 2 } else { i + 1 };
            if let Some(close) = chars[start..].iter().position(|&x| x == ']').map(|p| p + start) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = chars[close + 2..].iter().position(|&x| x == ')').map(|p| p + close + 2) {
                        push(&mut out, &mut cur);
                        let label: String = chars[start..close].iter().collect();
                        let url: String = chars[close + 2..end].iter().collect();
                        let url = url.split_whitespace().next().unwrap_or("").to_string();
                        if is_img {
                            let alt = if label.is_empty() { "image".to_string() } else { label };
                            out.push(Span { text: format!("[{alt}]"), italic: true, ..Default::default() });
                        } else {
                            for mut s in inline(&label) {
                                s.link = Some(url.clone());
                                s.bold |= bold;
                                s.italic |= italic;
                                s.strike |= strike;
                                out.push(s);
                            }
                        }
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        // Adresse entre chevrons <https://…>
        if c == '<' {
            if let Some(end) = chars[i + 1..].iter().position(|&x| x == '>').map(|p| p + i + 1) {
                let url: String = chars[i + 1..end].iter().collect();
                if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
                    push(&mut out, &mut cur);
                    out.push(Span { text: url.clone(), link: Some(url), ..Default::default() });
                    i = end + 1;
                    continue;
                }
            }
        }
        // Barré ~~
        if c == '~' && chars.get(i + 1) == Some(&'~') && (strike || find_close(&chars, i + 2, &['~', '~']).is_some()) {
            push(&mut out, &mut cur);
            strike = !strike;
            i += 2;
            continue;
        }
        // Gras ** ou __, italique * ou _
        if c == '*' || c == '_' {
            let double = chars.get(i + 1) == Some(&c);
            // « _ » au milieu d'un mot (nom_de_fichier) n'est pas une mise en forme
            let in_word = c == '_'
                && i > 0
                && chars[i - 1].is_alphanumeric()
                && chars.get(i + if double { 2 } else { 1 }).is_some_and(|n| n.is_alphanumeric());
            if !in_word {
                if double {
                    if bold || find_close(&chars, i + 2, &[c, c]).is_some() {
                        push(&mut out, &mut cur);
                        bold = !bold;
                        i += 2;
                        continue;
                    }
                } else {
                    let opens = !italic && chars.get(i + 1).is_some_and(|n| !n.is_whitespace()) && find_close(&chars, i + 1, &[c]).is_some();
                    if italic || opens {
                        push(&mut out, &mut cur);
                        italic = !italic;
                        i += 1;
                        continue;
                    }
                }
            }
        }
        if cur.text.is_empty() {
            cur.bold = bold;
            cur.italic = italic;
            cur.strike = strike;
        }
        cur.text.push(c);
        i += 1;
    }
    push(&mut out, &mut cur);
    out
}

/// Texte brut d'une ligne mise en forme
#[cfg(test)]
pub fn plain(inl: &Inline) -> String {
    inl.iter().map(|s| s.text.as_str()).collect()
}

// ---------------------------------------------------------------- aide à la saisie

/// Mises en forme proposées par l'éditeur (barre d'outils et aide Markdown)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MdAction {
    Bold,
    Italic,
    Strike,
    Code,
    Link,
    Image,
    H1,
    H2,
    H3,
    Bullet,
    Numbered,
    Task,
    Quote,
    CodeBlock,
    Table,
    Rule,
}

impl MdAction {
    pub const ALL: [MdAction; 16] = [
        MdAction::H1,
        MdAction::H2,
        MdAction::H3,
        MdAction::Bold,
        MdAction::Italic,
        MdAction::Strike,
        MdAction::Code,
        MdAction::Link,
        MdAction::Image,
        MdAction::Bullet,
        MdAction::Numbered,
        MdAction::Task,
        MdAction::Quote,
        MdAction::CodeBlock,
        MdAction::Table,
        MdAction::Rule,
    ];

    /// Nom, exemple de syntaxe et explication pour l'aide
    pub fn help(self) -> (&'static str, &'static str, &'static str) {
        match self {
            MdAction::H1 => (t!("Titre"), "# Titre", t!("Titre principal du document")),
            MdAction::H2 => (t!("Sous-titre"), "## Sous-titre", t!("Section")),
            MdAction::H3 => (t!("Intertitre"), "### Intertitre", t!("Sous-section")),
            MdAction::Bold => (t!("Gras"), "**texte**", t!("Ctrl+B")),
            MdAction::Italic => (t!("Italique"), "*texte*", t!("Ctrl+I")),
            MdAction::Strike => (t!("Barré"), "~~texte~~", ""),
            MdAction::Code => (t!("Code"), "`code`", t!("Nom de fichier, commande")),
            MdAction::Link => (t!("Lien"), "[texte](https://…)", t!("Ctrl+K")),
            MdAction::Image => (t!("Image"), "![description](image.png)", t!("Chemin relatif au fichier")),
            MdAction::Bullet => (t!("Liste à puces"), "- élément", t!("Deux espaces devant : sous-liste")),
            MdAction::Numbered => (t!("Liste numérotée"), "1. élément", ""),
            MdAction::Task => (t!("Case à cocher"), "- [ ] à faire", t!("[x] : cochée")),
            MdAction::Quote => (t!("Citation"), "> texte", ""),
            MdAction::CodeBlock => (t!("Bloc de code"), "```", t!("Le texte garde sa mise en page")),
            MdAction::Table => (t!("Tableau"), "| A | B |", t!("Colonnes séparées par |")),
            MdAction::Rule => (t!("Trait de séparation"), "---", ""),
        }
    }
}

/// Applique une mise en forme au texte. `sel` : sélection en caractères (début, fin).
/// Rend la nouvelle sélection. Une deuxième application enlève la mise en forme
/// (gras, italique, titres, listes, citation).
pub fn apply(text: &mut String, sel: (usize, usize), action: MdAction) -> (usize, usize) {
    let mut chars: Vec<char> = text.chars().collect();
    let (a, b) = (sel.0.min(sel.1).min(chars.len()), sel.0.max(sel.1).min(chars.len()));
    let s = |v: &[char]| v.iter().collect::<String>();
    let result = match action {
        MdAction::Bold => wrap(&mut chars, a, b, "**", t!("texte en gras")),
        MdAction::Italic => wrap(&mut chars, a, b, "*", t!("texte en italique")),
        MdAction::Strike => wrap(&mut chars, a, b, "~~", t!("texte barré")),
        MdAction::Code => wrap(&mut chars, a, b, "`", t!("code")),
        MdAction::Link | MdAction::Image => {
            let label = if a == b { if action == MdAction::Link { t!("texte du lien").to_string() } else { t!("description").to_string() } } else { s(&chars[a..b]) };
            let (open, url) = if action == MdAction::Link { ("[", "https://") } else { ("![", "image.png") };
            let ins = format!("{open}{label}]({url})");
            let start_url = a + open.chars().count() + label.chars().count() + 2;
            chars.splice(a..b, ins.chars());
            // Lien : l'adresse est à taper ; image : la description
            if action == MdAction::Link {
                (start_url, start_url + url.chars().count())
            } else {
                (a + 2, a + 2 + label.chars().count())
            }
        }
        MdAction::H1 => prefix_lines(&mut chars, a, b, "# ", true),
        MdAction::H2 => prefix_lines(&mut chars, a, b, "## ", true),
        MdAction::H3 => prefix_lines(&mut chars, a, b, "### ", true),
        MdAction::Bullet => prefix_lines(&mut chars, a, b, "- ", false),
        MdAction::Numbered => prefix_lines(&mut chars, a, b, "1. ", false),
        MdAction::Task => prefix_lines(&mut chars, a, b, "- [ ] ", false),
        MdAction::Quote => prefix_lines(&mut chars, a, b, "> ", false),
        MdAction::CodeBlock => {
            let body = if a == b { t!("code").to_string() } else { s(&chars[a..b]) };
            let lead = block_lead(&chars, a);
            let ins = format!("{lead}```\n{body}\n```\n");
            let start = a + lead.chars().count() + 4;
            chars.splice(a..b, ins.chars());
            (start, start + body.chars().count())
        }
        MdAction::Table => {
            let lead = block_lead(&chars, b);
            let (c1, c2, cell) = (t!("Colonne 1"), t!("Colonne 2"), t!("texte"));
            let ins = format!("{lead}| {c1} | {c2} |\n| --- | --- |\n| {cell} | {cell} |\n");
            let start = b + lead.chars().count() + 2;
            chars.splice(b..b, ins.chars());
            (start, start + c1.chars().count())
        }
        MdAction::Rule => {
            let lead = block_lead(&chars, b);
            let ins = format!("{lead}---\n");
            chars.splice(b..b, ins.chars());
            let end = b + ins.chars().count();
            (end, end)
        }
    };
    *text = chars.into_iter().collect();
    result
}

/// Ce qu'il faut ajouter devant un bloc pour qu'il commence après une ligne vide
fn block_lead(chars: &[char], at: usize) -> &'static str {
    if at == 0 {
        ""
    } else if chars[..at].ends_with(&['\n', '\n']) {
        ""
    } else if chars[at - 1] == '\n' {
        "\n"
    } else {
        "\n\n"
    }
}

/// Entoure la sélection de `mark` ; si elle l'est déjà, enlève les marques
fn wrap(chars: &mut Vec<char>, a: usize, b: usize, mark: &str, placeholder: &str) -> (usize, usize) {
    let m: Vec<char> = mark.chars().collect();
    let n = m.len();
    // Déjà entouré : on enlève (deuxième clic sur « Gras »)
    if a >= n && b + n <= chars.len() && chars[a - n..a] == m[..] && chars[b..b + n] == m[..] {
        chars.drain(b..b + n);
        chars.drain(a - n..a);
        return (a - n, b - n);
    }
    // Espaces autour de la sélection laissés dehors (« **mot** » et pas « **mot **»)
    let (mut a2, mut b2) = (a, b);
    while a2 < b2 && chars[a2].is_whitespace() {
        a2 += 1;
    }
    while b2 > a2 && chars[b2 - 1].is_whitespace() {
        b2 -= 1;
    }
    if a2 == b2 {
        let p: Vec<char> = placeholder.chars().collect();
        let ins: Vec<char> = m.iter().chain(p.iter()).chain(m.iter()).copied().collect();
        chars.splice(a2..a2, ins);
        return (a2 + n, a2 + n + p.len());
    }
    chars.splice(b2..b2, m.iter().copied());
    chars.splice(a2..a2, m.iter().copied());
    (a2 + n, b2 + n)
}

/// Préfixe de titre ou de liste déjà présent au début de la ligne
fn line_prefix(line: &[char]) -> usize {
    let s: String = line.iter().collect();
    let hashes = s.chars().take_while(|c| *c == '#').count();
    if hashes > 0 && hashes <= 6 && s[hashes..].starts_with(' ') {
        return hashes + 1;
    }
    for p in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ ", "> "] {
        if s.starts_with(p) {
            return p.chars().count();
        }
    }
    let digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && (s[digits..].starts_with(". ") || s[digits..].starts_with(") ")) {
        return digits + 2;
    }
    0
}

/// Ajoute `prefix` au début de chaque ligne touchée par la sélection, ou l'enlève si
/// toutes l'ont déjà. Les listes numérotées comptent 1, 2, 3… ; un titre remplace un
/// autre préfixe.
fn prefix_lines(chars: &mut Vec<char>, a: usize, b: usize, prefix: &str, replace: bool) -> (usize, usize) {
    let start = chars[..a].iter().rposition(|c| *c == '\n').map_or(0, |p| p + 1);
    let end = chars[b..].iter().position(|c| *c == '\n').map_or(chars.len(), |p| p + b);
    let block: String = chars[start..end].iter().collect();
    let lines: Vec<&str> = block.split('\n').collect();
    let numbered = prefix == "1. ";
    let has = |l: &str, i: usize| {
        if numbered {
            l.starts_with(&format!("{}. ", i + 1))
        } else {
            l.starts_with(prefix)
        }
    };
    let all = lines.iter().enumerate().all(|(i, l)| l.trim().is_empty() || has(l, i));
    let mut out = Vec::new();
    let mut n = 0;
    for l in lines {
        if l.trim().is_empty() {
            out.push(l.to_string());
            continue;
        }
        let lc: Vec<char> = l.chars().collect();
        if all {
            let p = line_prefix(&lc);
            out.push(lc[p..].iter().collect());
        } else {
            let p = if replace || line_prefix(&lc) > 0 { line_prefix(&lc) } else { 0 };
            let rest: String = lc[p..].iter().collect();
            n += 1;
            let pre = if numbered { format!("{n}. ") } else { prefix.to_string() };
            out.push(format!("{pre}{rest}"));
        }
    }
    let new: String = out.join("\n");
    let len = new.chars().count();
    chars.splice(start..end, new.chars());
    (start, start + len)
}

// ---------------------------------------------------------------- rendu

mod render {
    use super::*;
    use eframe::egui::{self, RichText};

    fn rich(s: &Span, size: f32, strong: bool) -> RichText {
        let mut r = RichText::new(s.text.as_str()).size(size);
        if s.code {
            r = r.monospace().size(size * 0.92).background_color(egui::Color32::from_gray(128).gamma_multiply(0.18));
        }
        if s.bold || strong {
            r = r.strong();
        }
        if s.italic {
            r = r.italics();
        }
        if s.strike {
            r = r.strikethrough();
        }
        r
    }

    /// Une ligne mise en forme, avec retour à la ligne automatique
    fn line(ui: &mut egui::Ui, inl: &Inline, size: f32, strong: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for s in inl {
                match &s.link {
                    Some(url) => {
                        ui.hyperlink_to(rich(s, size, strong), url.as_str());
                    }
                    None => {
                        ui.label(rich(s, size, strong));
                    }
                }
            }
        });
    }

    /// Affiche le document
    pub fn show(ui: &mut egui::Ui, blocks: &[Block]) {
        let base = 13.5;
        let code_bg = ui.visuals().code_bg_color;
        let weak = ui.visuals().weak_text_color();
        for (n, b) in blocks.iter().enumerate() {
            if n > 0 {
                ui.add_space(6.0);
            }
            match b {
                Block::Heading(level, inl) => {
                    let size = match level {
                        1 => base * 1.6,
                        2 => base * 1.35,
                        3 => base * 1.18,
                        _ => base * 1.05,
                    };
                    if n > 0 {
                        ui.add_space(4.0);
                    }
                    line(ui, inl, size, true);
                    if *level <= 2 {
                        ui.separator();
                    }
                }
                Block::Paragraph(inl) => line(ui, inl, base, false),
                Block::Code(lang, text) => {
                    egui::Frame::none().fill(code_bg).rounding(6.0).inner_margin(8.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        // Langue annoncée (« rust », « yaml »…), en petit
                        if !lang.is_empty() {
                            ui.label(RichText::new(lang.as_str()).small().color(weak));
                        }
                        ui.add(egui::Label::new(RichText::new(text.as_str()).monospace().size(12.0)).extend());
                    });
                }
                Block::Quote(lines) => {
                    let r = ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.vertical(|ui| {
                            for l in lines {
                                let mut l = l.clone();
                                for s in l.iter_mut() {
                                    s.italic = true;
                                }
                                line(ui, &l, base, false);
                            }
                        });
                    });
                    let rect = r.response.rect;
                    ui.painter().line_segment(
                        [egui::pos2(rect.left() + 3.0, rect.top()), egui::pos2(rect.left() + 3.0, rect.bottom())],
                        egui::Stroke::new(3.0_f32, weak),
                    );
                }
                Block::List(items) => {
                    for it in items {
                        ui.horizontal_top(|ui| {
                            ui.add_space(4.0 + 18.0 * it.level as f32);
                            let mark = match (it.task, &it.number) {
                                (Some(true), _) => "☑".to_string(),
                                (Some(false), _) => "☐".to_string(),
                                (None, Some(num)) => num.clone(),
                                (None, None) => if it.level % 2 == 0 { "•" } else { "◦" }.to_string(),
                            };
                            ui.add_sized([22.0, base + 4.0], egui::Label::new(RichText::new(mark).size(base)));
                            ui.vertical(|ui| line(ui, &it.text, base, false));
                        });
                    }
                }
                Block::Table(head, rows) => {
                    egui::ScrollArea::horizontal().id_salt(("md_table", n)).show(ui, |ui| {
                        egui::Grid::new(("md_grid", n)).striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
                            for h in head {
                                line(ui, h, base, true);
                            }
                            ui.end_row();
                            for row in rows {
                                for c in row {
                                    line(ui, c, base, false);
                                }
                                ui.end_row();
                            }
                        });
                    });
                }
                Block::Rule => {
                    ui.separator();
                }
            }
        }
    }
}

pub use render::show;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mise_en_forme() {
        let l = inline("Un **gras**, un *italique*, du `code` et ~~barré~~.");
        assert_eq!(plain(&l), "Un gras, un italique, du code et barré.");
        assert!(l.iter().any(|s| s.text == "gras" && s.bold));
        assert!(l.iter().any(|s| s.text == "italique" && s.italic && !s.bold));
        assert!(l.iter().any(|s| s.text == "code" && s.code));
        assert!(l.iter().any(|s| s.text == "barré" && s.strike));
        // Lien, image, adresse brute
        let l = inline("Voir [le site](https://exemple.ch \"titre\"), ![logo](a.png) et <https://a.ch>");
        assert!(l.iter().any(|s| s.text == "le site" && s.link.as_deref() == Some("https://exemple.ch")));
        assert!(l.iter().any(|s| s.text == "[logo]"));
        assert!(l.iter().any(|s| s.text == "https://a.ch" && s.link.is_some()));
        // « _ » dans un nom de fichier, astérisque seul, échappement
        assert_eq!(plain(&inline("mon_fichier_final.md")), "mon_fichier_final.md");
        assert!(inline("mon_fichier_final.md").iter().all(|s| !s.italic));
        assert_eq!(plain(&inline("3 * 4 = 12")), "3 * 4 = 12");
        assert_eq!(plain(&inline(r"\*pas italique\*")), "*pas italique*");
    }

    #[test]
    fn blocs() {
        let md = "---\ntitre: Essai\n---\n# Titre\n\nUn paragraphe\nsur deux lignes.\n\n## Liste\n- un\n- [x] fait\n  - sous-point\n1. premier\n2) deuxième\n\n> cité\n\n```rust\nfn main() {}\n```\n\n| A | B |\n|---|:-:|\n| 1 | 2 |\n\n---\nSous-titre\n----------\n";
        let b = parse(md);
        assert_eq!(b[0], Block::Code("yaml".into(), "titre: Essai".into()));
        assert!(matches!(&b[1], Block::Heading(1, t) if plain(t) == "Titre"));
        assert!(matches!(&b[2], Block::Paragraph(t) if plain(t) == "Un paragraphe sur deux lignes."));
        assert!(matches!(&b[3], Block::Heading(2, _)));
        let Block::List(items) = &b[4] else { panic!("liste attendue : {:?}", b[4]) };
        assert_eq!(items.len(), 5);
        assert_eq!(items[1].task, Some(true));
        assert_eq!(items[2].level, 1);
        assert_eq!(items[3].number.as_deref(), Some("1."));
        assert_eq!(items[4].number.as_deref(), Some("2."));
        assert!(matches!(&b[5], Block::Quote(q) if q.len() == 1));
        assert_eq!(b[6], Block::Code("rust".into(), "fn main() {}".into()));
        let Block::Table(head, rows) = &b[7] else { panic!("tableau attendu") };
        assert_eq!(head.len(), 2);
        assert_eq!(rows.len(), 1);
        assert_eq!(b[8], Block::Rule);
        assert!(matches!(&b[9], Block::Heading(2, t) if plain(t) == "Sous-titre"));
        assert_eq!(b.len(), 10);
    }

    #[test]
    fn aide_a_la_saisie() {
        let mut t = String::from("Un mot ici");
        // Gras sur « mot », puis une deuxième fois : enlevé
        let sel = apply(&mut t, (3, 6), MdAction::Bold);
        assert_eq!(t, "Un **mot** ici");
        assert_eq!(sel, (5, 8));
        let sel = apply(&mut t, sel, MdAction::Bold);
        assert_eq!(t, "Un mot ici");
        assert_eq!(sel, (3, 6));
        // Sans sélection : texte d'exemple sélectionné
        let mut t = String::new();
        let sel = apply(&mut t, (0, 0), MdAction::Italic);
        assert_eq!(t, "*texte en italique*");
        assert_eq!(sel, (1, 18));
        // Espaces laissés dehors
        let mut t = String::from("a mot b");
        apply(&mut t, (1, 6), MdAction::Bold);
        assert_eq!(t, "a **mot** b");
        // Lien : l'adresse est sélectionnée
        let mut t = String::from("voir site");
        let sel = apply(&mut t, (5, 9), MdAction::Link);
        assert_eq!(t, "voir [site](https://)");
        assert_eq!(t.chars().skip(sel.0).take(sel.1 - sel.0).collect::<String>(), "https://");
        // Titres : ajout, remplacement, retrait
        let mut t = String::from("Intro\nTitre\nfin");
        apply(&mut t, (8, 8), MdAction::H2);
        assert_eq!(t, "Intro\n## Titre\nfin");
        apply(&mut t, (8, 8), MdAction::H1);
        assert_eq!(t, "Intro\n# Titre\nfin");
        apply(&mut t, (8, 8), MdAction::H1);
        assert_eq!(t, "Intro\nTitre\nfin");
        // Liste numérotée sur trois lignes, puis retrait
        let mut t = String::from("un\ndeux\ntrois");
        let sel = apply(&mut t, (0, 12), MdAction::Numbered);
        assert_eq!(t, "1. un\n2. deux\n3. trois");
        apply(&mut t, sel, MdAction::Numbered);
        assert_eq!(t, "un\ndeux\ntrois");
        // Liste à puces sur une liste numérotée : les numéros sont remplacés
        let mut t = String::from("1. un\n2. deux");
        apply(&mut t, (0, 8), MdAction::Bullet);
        assert_eq!(t, "- un\n- deux");
        // Blocs : précédés d'une ligne vide
        let mut t = String::from("texte");
        apply(&mut t, (5, 5), MdAction::Table);
        assert!(t.starts_with("texte\n\n| Colonne 1 | Colonne 2 |\n| --- | --- |\n"));
        assert!(matches!(parse(&t)[1], Block::Table(_, _)));
        let mut t = String::from("ligne\n");
        let sel = apply(&mut t, (6, 6), MdAction::CodeBlock);
        assert_eq!(t, "ligne\n\n```\ncode\n```\n");
        assert_eq!(t.chars().skip(sel.0).take(sel.1 - sel.0).collect::<String>(), "code");
        // Sélection hors limites : bornée, pas de panique
        let mut t = String::from("abc");
        apply(&mut t, (10, 2), MdAction::Quote);
        assert_eq!(t, "> abc");
    }

    #[test]
    fn robustesse() {
        // Délimiteurs non fermés et lignes bizarres : pas de panique, texte conservé
        for t in ["**gras sans fin", "`code", "[lien](", "![", "~~", "_", "*", "| a |", "#", "#titre", "    ", "```"] {
            let _ = parse(t);
            let _ = inline(t);
        }
        assert_eq!(plain(&inline("**gras sans fin")), "**gras sans fin");
        assert!(matches!(&parse("#titre")[0], Block::Paragraph(_)));
    }
}
