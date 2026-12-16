//! Tri à plusieurs critères : « par type, puis par date, puis par nom ».
//!
//! Une `SortChain` est une liste de 1 à 4 niveaux, chacun avec son critère et son sens.
//! Le premier niveau départage tout ; en cas d'égalité, le suivant décide, et ainsi de
//! suite. Le nom sert toujours de dernier recours, pour un ordre stable.
//!
//! Gestes (liste et grille) :
//! - clic sur un critère : il devient le seul (ou son sens s'inverse s'il est déjà premier) ;
//! - Maj+clic : il s'ajoute comme critère suivant (ou son sens s'inverse s'il y est déjà).
//!
//! La chaîne s'écrit en texte dans les préférences : `type+,date-,nom+`.

use std::cmp::Ordering;
use std::sync::atomic::{AtomicBool, Ordering as Mem};
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Kind,
    Size,
    Modified,
}

impl SortBy {
    pub const ALL: [SortBy; 4] = [SortBy::Name, SortBy::Modified, SortBy::Size, SortBy::Kind];

    pub fn label(self) -> &'static str {
        match self {
            SortBy::Name => t!("Nom"),
            SortBy::Kind => t!("Type"),
            SortBy::Size => t!("Taille"),
            SortBy::Modified => t!("Date"),
        }
    }

    /// Sens habituel, comme Nautilus : les plus récents et les plus gros d'abord
    pub fn default_asc(self) -> bool {
        !matches!(self, SortBy::Modified | SortBy::Size)
    }

    fn word(self) -> &'static str {
        match self {
            SortBy::Name => "nom",
            SortBy::Kind => "type",
            SortBy::Size => "taille",
            SortBy::Modified => "date",
        }
    }

    fn from_word(w: &str) -> Option<SortBy> {
        SortBy::ALL.into_iter().find(|s| s.word() == w)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    pub by: SortBy,
    pub asc: bool,
}

/// Ce qu'il faut savoir d'un élément pour le trier (les champs sont précalculés :
/// aucune allocation pendant le tri)
pub trait Sortable {
    /// Clé du nom (minuscules, sans accents), voir `natural::sort_key`
    fn sort_key(&self) -> &str;
    fn name(&self) -> &str;
    fn kind_label(&self) -> &str;
    fn is_dir(&self) -> bool;
    /// Taille d'un fichier, ou nombre d'éléments d'un dossier
    fn amount(&self) -> Option<u64>;
    fn modified(&self) -> Option<SystemTime>;
}

pub const MAX_LEVELS: usize = 4;

/// Dossiers toujours en tête et par nom (A à Z), les fichiers suivant la chaîne de
/// tri. Exemple : dossiers d'élèves dans l'ordre, derniers fichiers rendus en haut.
/// Réglage global lu à chaque comparaison (une lecture atomique, sans verrou).
static DIRS_BY_NAME: AtomicBool = AtomicBool::new(false);

pub fn set_dirs_by_name(on: bool) {
    DIRS_BY_NAME.store(on, Mem::Relaxed);
}

pub fn dirs_by_name() -> bool {
    DIRS_BY_NAME.load(Mem::Relaxed)
}

/// Comparaison complète d'une vue : dossiers d'abord si demandé, puis la chaîne.
/// Avec « dossiers par nom », les dossiers passent toujours avant les fichiers et
/// se classent par nom ; seuls les fichiers suivent la chaîne.
pub fn compare_items<T: Sortable>(chain: &SortChain, a: &T, b: &T, dirs_first: bool) -> Ordering {
    if dirs_by_name() {
        return match (a.is_dir(), b.is_dir()) {
            (true, true) => crate::natural::compare(a.name(), b.name()),
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => chain.compare(a, b),
        };
    }
    let dirs = if dirs_first { b.is_dir().cmp(&a.is_dir()) } else { Ordering::Equal };
    dirs.then_with(|| chain.compare(a, b))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortChain(Vec<Level>);

impl Default for SortChain {
    fn default() -> Self {
        SortChain::single(SortBy::Name)
    }
}

impl SortChain {
    pub fn single(by: SortBy) -> Self {
        SortChain(vec![Level { by, asc: by.default_asc() }])
    }

    pub fn levels(&self) -> &[Level] {
        &self.0
    }

    pub fn primary(&self) -> Level {
        self.0[0]
    }

    pub fn contains(&self, by: SortBy) -> bool {
        self.0.iter().any(|l| l.by == by)
    }

    /// Rang (1, 2…) et sens d'un critère dans la chaîne
    pub fn position(&self, by: SortBy) -> Option<(usize, bool)> {
        self.0.iter().position(|l| l.by == by).map(|i| (i + 1, self.0[i].asc))
    }

    /// Clic simple : critère unique, ou sens inversé s'il est déjà le premier
    pub fn click(&mut self, by: SortBy) {
        if self.0[0].by == by {
            // Déjà premier : on garde la chaîne et on inverse le sens
            self.0[0].asc = !self.0[0].asc;
        } else {
            *self = SortChain::single(by);
        }
    }

    /// Maj+clic ou « puis » : critère suivant, ou sens inversé s'il y est déjà
    pub fn add(&mut self, by: SortBy) {
        match self.0.iter().position(|l| l.by == by) {
            Some(i) => self.0[i].asc = !self.0[i].asc,
            None if self.0.len() < MAX_LEVELS => self.0.push(Level { by, asc: by.default_asc() }),
            None => {}
        }
    }

    pub fn toggle(&mut self, i: usize) {
        if let Some(l) = self.0.get_mut(i) {
            l.asc = !l.asc;
        }
    }

    /// Change le critère du niveau `i` ; s'il est déjà utilisé ailleurs, les deux
    /// niveaux échangent leur critère
    pub fn set(&mut self, i: usize, by: SortBy) {
        if i >= self.0.len() || self.0[i].by == by {
            return;
        }
        if let Some(j) = self.0.iter().position(|l| l.by == by) {
            self.0.swap(i, j);
        } else {
            self.0[i] = Level { by, asc: by.default_asc() };
        }
    }

    pub fn remove(&mut self, i: usize) {
        if self.0.len() > 1 && i < self.0.len() {
            self.0.remove(i);
        }
    }

    /// Critères pas encore utilisés
    pub fn unused(&self) -> Vec<SortBy> {
        SortBy::ALL.into_iter().filter(|s| !self.contains(*s)).collect()
    }

    pub fn compare<T: Sortable>(&self, a: &T, b: &T) -> Ordering {
        // Ordre de GNOME Fichiers (voir natural::compare)
        let by_name = || crate::natural::compare(a.name(), b.name());
        for l in &self.0 {
            let o = match l.by {
                SortBy::Name => by_name(),
                SortBy::Kind => a.kind_label().cmp(b.kind_label()),
                // Dossiers et fichiers ne se comparent pas en taille : nombre d'éléments
                // d'un côté, octets de l'autre
                SortBy::Size => a.is_dir().cmp(&b.is_dir()).then_with(|| a.amount().cmp(&b.amount())),
                SortBy::Modified => a.modified().cmp(&b.modified()),
            };
            let o = if l.asc { o } else { o.reverse() };
            if o != Ordering::Equal {
                return o;
            }
        }
        by_name()
    }

    /// « Type ↑, puis Date ↓ »
    pub fn describe(&self) -> String {
        self.0
            .iter()
            .map(|l| format!("{} {}", l.by.label(), if l.asc { "↑" } else { "↓" }))
            .collect::<Vec<_>>()
            .join(", puis ")
    }

    pub fn to_text(&self) -> String {
        self.0.iter().map(|l| format!("{}{}", l.by.word(), if l.asc { '+' } else { '-' })).collect::<Vec<_>>().join(",")
    }

    pub fn parse(text: &str) -> Option<SortChain> {
        let mut v: Vec<Level> = Vec::new();
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let (word, asc) = match part.strip_suffix('-') {
                Some(w) => (w, false),
                None => (part.strip_suffix('+').unwrap_or(part), true),
            };
            let by = SortBy::from_word(word.trim())?;
            if !v.iter().any(|l| l.by == by) && v.len() < MAX_LEVELS {
                v.push(Level { by, asc });
            }
        }
        (!v.is_empty()).then_some(SortChain(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    struct F {
        key: String,
        kind: &'static str,
        size: u64,
        days: u64,
        dir: bool,
    }

    impl Sortable for F {
        fn sort_key(&self) -> &str {
            &self.key
        }
        fn name(&self) -> &str {
            &self.key
        }
        fn kind_label(&self) -> &str {
            self.kind
        }
        fn is_dir(&self) -> bool {
            self.dir
        }
        fn amount(&self) -> Option<u64> {
            Some(self.size)
        }
        fn modified(&self) -> Option<SystemTime> {
            Some(UNIX_EPOCH + Duration::from_secs(self.days * 86_400))
        }
    }

    fn f(name: &str, kind: &'static str, days: u64) -> F {
        F { key: name.into(), kind, size: 0, days, dir: false }
    }

    #[test]
    fn type_puis_date_puis_nom() {
        let mut v = vec![
            f("b.pdf", "PDF", 1),
            f("a.docx", "Document", 5),
            f("c.pdf", "PDF", 9),
            f("z.docx", "Document", 5),
            f("a.pdf", "PDF", 9),
        ];
        let mut c = SortChain::single(SortBy::Kind);
        c.add(SortBy::Modified);
        c.add(SortBy::Name);
        assert_eq!(c.describe(), "Type ↑, puis Date ↓, puis Nom ↑");
        v.sort_by(|a, b| c.compare(a, b));
        let names: Vec<&str> = v.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(names, ["a.docx", "z.docx", "a.pdf", "c.pdf", "b.pdf"]);
    }

    #[test]
    fn gestes_et_texte() {
        let mut c = SortChain::default();
        c.click(SortBy::Name);
        assert!(!c.primary().asc);
        c.click(SortBy::Modified);
        assert_eq!(c.levels(), &[Level { by: SortBy::Modified, asc: false }]);
        c.add(SortBy::Kind);
        c.add(SortBy::Kind);
        assert_eq!(c.position(SortBy::Kind), Some((2, false)));
        c.set(1, SortBy::Modified);
        assert_eq!(c.levels()[0].by, SortBy::Kind);
        assert_eq!(c.unused(), vec![SortBy::Name, SortBy::Size]);
        c.remove(0);
        c.remove(0);
        assert_eq!(c.levels().len(), 1);
        let t = "type+,date-,nom+";
        assert_eq!(SortChain::parse(t).unwrap().to_text(), t);
        assert_eq!(SortChain::parse("date-,date+").unwrap().levels().len(), 1);
        assert!(SortChain::parse("couleur").is_none());
        assert!(SortChain::parse("").is_none());
    }

    #[test]
    fn dossiers_par_nom_fichiers_par_date() {
        let d = |n: &str, days| F { key: n.into(), kind: "Dossier", size: 0, days, dir: true };
        let mut v = vec![f("ancien.pdf", "PDF", 1), d("zoé", 9), f("recent.pdf", "PDF", 9), d("anna", 1), f("milieu.pdf", "PDF", 5)];
        let c = SortChain::single(SortBy::Modified); // date, plus récent d'abord
        set_dirs_by_name(true);
        v.sort_by(|a, b| compare_items(&c, a, b, false));
        set_dirs_by_name(false);
        let noms: Vec<&str> = v.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(noms, ["anna", "zoé", "recent.pdf", "milieu.pdf", "ancien.pdf"]);
        // Sans l'option : dossiers en tête mais eux aussi par date
        v.sort_by(|a, b| compare_items(&c, a, b, true));
        let noms: Vec<&str> = v.iter().map(|x| x.key.as_str()).collect();
        assert_eq!(noms, ["zoé", "anna", "recent.pdf", "milieu.pdf", "ancien.pdf"]);
    }
}
