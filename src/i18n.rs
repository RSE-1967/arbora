//! Traductions de l'interface.
//!
//! Le texte source est le français, écrit tel quel dans le code : `t!("Ouvrir")`
//! pour un texte fixe, `tf!("« {} » créé", nom)` pour un texte avec des valeurs.
//! `table.rs` donne, pour chaque texte français, l'anglais, l'allemand et
//! l'italien. Un texte absent de la table reste en français : rien ne casse, et le
//! test `table_complete` signale l'oubli.
//!
//! La langue est celle du système (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`,
//! puis la langue de Windows ou de macOS), sauf si les Préférences en imposent une.
//! Elle se change pendant que l'application tourne : la prochaine image est
//! dessinée dans la nouvelle langue.
//!
//! RSE-FS — créé par Roberto Segalla (RSE).

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

mod table;

/// Texte fixe traduit : `t!("Ouvrir")`
macro_rules! t {
    ($s:literal) => {
        $crate::i18n::tr($s)
    };
}

/// Texte traduit avec des valeurs : `tf!("{} éléments", n)`. Dans la table, une
/// traduction peut changer l'ordre des valeurs avec `{0}`, `{1}`…
macro_rules! tf {
    ($s:literal $(, $a:expr)* $(,)?) => {
        $crate::i18n::fill($crate::i18n::tr($s), &[$(&$a as &dyn ::std::fmt::Display),*])
    };
}

/// Langues de l'interface, dans l'ordre des colonnes de `table.rs`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Fr = 0,
    En = 1,
    De = 2,
    It = 3,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::Fr, Lang::En, Lang::De, Lang::It];

    /// Code enregistré dans les préférences (« fr », « en »…)
    pub fn code(self) -> &'static str {
        match self {
            Lang::Fr => "fr",
            Lang::En => "en",
            Lang::De => "de",
            Lang::It => "it",
        }
    }

    /// Nom de la langue dans cette langue (liste des Préférences)
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::Fr => "Français",
            Lang::En => "English",
            Lang::De => "Deutsch",
            Lang::It => "Italiano",
        }
    }

    /// « fr_CH.UTF-8 », « de-CH », « it », « en_US@euro »… Le suisse allemand
    /// (« gsw ») prend l'allemand.
    pub fn from_code(s: &str) -> Option<Lang> {
        let lang = s.split(['_', '-', '.', '@']).next()?.to_ascii_lowercase();
        Some(match lang.as_str() {
            "fr" => Lang::Fr,
            "en" => Lang::En,
            "de" | "gsw" => Lang::De,
            "it" => Lang::It,
            _ => return None,
        })
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(Lang::Fr as u8);

/// Langue de l'interface
pub fn current() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::En,
        2 => Lang::De,
        3 => Lang::It,
        _ => Lang::Fr,
    }
}

pub fn set(l: Lang) {
    CURRENT.store(l as u8, Ordering::Relaxed);
}

/// Applique le réglage des Préférences : « » (langue du système) ou un code
pub fn apply(setting: &str) {
    set(Lang::from_code(setting).unwrap_or_else(system));
}

/// Langue du système. Une langue que RSE-FS ne connaît pas donne l'anglais.
pub fn system() -> Lang {
    // GNOME : LANGUAGE est une liste de préférences (« fr_CH:fr:en »)
    if let Ok(v) = std::env::var("LANGUAGE") {
        if let Some(l) = v.split(':').find_map(Lang::from_code) {
            return l;
        }
    }
    // Ordre POSIX : la première variable définie décide
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        match std::env::var(var) {
            Ok(v) if !v.is_empty() && v != "C" && v != "POSIX" && !v.starts_with("C.") => {
                return Lang::from_code(&v).unwrap_or(Lang::En);
            }
            _ => {}
        }
    }
    // Windows et macOS : réglage régional de la session
    sys_locale::get_locale().and_then(|s| Lang::from_code(&s)).unwrap_or(Lang::En)
}

/// Index « texte français -> ligne de la table », construit une seule fois
fn index() -> &'static HashMap<&'static str, usize> {
    static INDEX: OnceLock<HashMap<&'static str, usize>> = OnceLock::new();
    INDEX.get_or_init(|| table::T.iter().enumerate().map(|(i, row)| (row[0], i)).collect())
}

/// Traduction d'un texte français. Le français est rendu tel quel, sans recherche.
pub fn tr(s: &'static str) -> &'static str {
    let l = current();
    if l == Lang::Fr {
        return s;
    }
    match index().get(s) {
        Some(&i) => {
            let t = table::T[i][l as usize];
            if t.is_empty() {
                s
            } else {
                t
            }
        }
        None => s,
    }
}

/// Remplace `{}` (valeur suivante) et `{0}`, `{1}`… (valeur par rang) ; `{{` et `}}`
/// donnent une accolade.
pub fn fill(template: &str, args: &[&dyn Display]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(template.len() + 16);
    let mut next = 0;
    let mut chars = template.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '{' if chars.peek().map(|p| p.1) == Some('{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek().map(|p| p.1) == Some('}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let rest = &template[i + 1..];
                let Some(close) = rest.find('}') else {
                    out.push_str(&template[i..]);
                    break;
                };
                let inner = &rest[..close];
                let k = if inner.is_empty() {
                    next += 1;
                    next - 1
                } else {
                    inner.parse().unwrap_or(usize::MAX)
                };
                if let Some(a) = args.get(k) {
                    let _ = write!(out, "{a}");
                }
                for _ in 0..=close {
                    chars.next();
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// Abréviations des mois
fn months(l: Lang) -> &'static [&'static str; 12] {
    match l {
        Lang::Fr => &["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."],
        Lang::En => &["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
        Lang::De => &["Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.", "Dez."],
        Lang::It => &["gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic"],
    }
}

/// Date courte : « 3 nov. », « Nov 3 », « 3. Nov. », avec l'année si elle est donnée
pub fn day_month(d: u32, m: u32, year: Option<i32>) -> String {
    let l = current();
    let name = months(l).get((m as usize).saturating_sub(1)).copied().unwrap_or("");
    match (l, year) {
        (Lang::En, None) => format!("{name} {d}"),
        (Lang::En, Some(y)) => format!("{name} {d}, {y}"),
        (Lang::De, None) => format!("{d}. {name}"),
        (Lang::De, Some(y)) => format!("{d}. {name} {y}"),
        (_, None) => format!("{d} {name}"),
        (_, Some(y)) => format!("{d} {name} {y}"),
    }
}

/// Date et heure complètes (format chrono) : 03.11.2026 17:34, ou 2026-11-03 17:34
/// en anglais (l'ordre jour/mois diffère entre pays anglophones)
pub fn datetime_format() -> &'static str {
    if current() == Lang::En {
        "%Y-%m-%d %H:%M"
    } else {
        "%d.%m.%Y %H:%M"
    }
}

/// Unités de taille, du kilo au téra (1 k = 1000, comme GNOME)
pub fn size_units() -> &'static [&'static str; 4] {
    if current() == Lang::Fr {
        &["Ko", "Mo", "Go", "To"]
    } else {
        &["kB", "MB", "GB", "TB"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        assert_eq!(Lang::from_code("fr_CH.UTF-8"), Some(Lang::Fr));
        assert_eq!(Lang::from_code("de-CH"), Some(Lang::De));
        assert_eq!(Lang::from_code("gsw"), Some(Lang::De));
        assert_eq!(Lang::from_code("it_IT@euro"), Some(Lang::It));
        assert_eq!(Lang::from_code("en"), Some(Lang::En));
        assert_eq!(Lang::from_code("es_ES"), None);
    }

    #[test]
    fn placeholders() {
        assert_eq!(fill("{} sur {}", &[&"a", &"b"]), "a sur b");
        assert_eq!(fill("{1} on {0}", &[&"a", &"b"]), "b on a");
        assert_eq!(fill("{{x}} {}", &[&3]), "{x} 3");
        assert_eq!(fill("sans valeur {}", &[]), "sans valeur ");
    }

    /// Chaque ligne a ses quatre langues, sans doublon, et le même nombre de valeurs
    /// à remplacer dans chaque langue
    #[test]
    fn table_coherent() {
        let mut seen = std::collections::HashSet::new();
        for row in table::T {
            assert!(seen.insert(row[0]), "doublon : {}", row[0]);
            let n = |s: &str| s.matches('{').count() - 2 * s.matches("{{").count();
            for t in &row[1..] {
                assert!(!t.is_empty(), "traduction manquante : {}", row[0]);
                assert_eq!(n(row[0]), n(t), "valeurs différentes : {} / {}", row[0], t);
            }
        }
    }

    /// Tous les textes passés à t! et tf! dans le code sont dans la table
    #[test]
    fn table_complete() {
        // Tous les .rs de src/, sous-dossiers compris (src/app/…)
        let mut files = Vec::new();
        let mut dirs = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("i18n.rs") && !path.ends_with("table.rs") {
                    files.push(path);
                }
            }
        }
        let mut missing = Vec::new();
        for path in files {
            let src = std::fs::read_to_string(&path).unwrap();
            for start in ["t!(\"", "tf!(\""] {
                let mut rest = src.as_str();
                while let Some(i) = rest.find(start) {
                    // « format!(" » contient aussi « t!(" » : le mot doit commencer là
                    let word = i == 0 || !rest[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_');
                    rest = &rest[i + start.len()..];
                    if !word {
                        continue;
                    }
                    let end = rest.find("\"").unwrap();
                    let key = rest[..end].replace("\\n", "\n");
                    if !index().contains_key(key.as_str()) {
                        missing.push(format!("{}: {key}", path.display()));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "textes sans traduction :\n{}", missing.join("\n"));
    }

    #[test]
    fn dates() {
        set(Lang::En);
        assert_eq!(day_month(3, 11, None), "Nov 3");
        set(Lang::De);
        assert_eq!(day_month(3, 11, Some(2024)), "3. Nov. 2024");
        set(Lang::Fr);
        assert_eq!(day_month(3, 11, None), "3 nov.");
    }
}
