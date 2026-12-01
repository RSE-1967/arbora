//! Recherche dans les sous-dossiers et « Partout ».
//!
//! La recherche du dossier affiché filtre la liste déjà chargée (`App::visible`).
//! Ici, on parcourt les dossiers dans un fil séparé et on envoie les résultats par
//! paquets, pour qu'ils s'affichent pendant la recherche :
//!
//! - avec des étiquettes (`#facture`), on part d'abord de l'index des étiquettes :
//!   réponse immédiate ; le parcours trouve ensuite les fichiers jamais vus ;
//! - le parcours ne lit que les noms (et l'attribut des étiquettes si la requête
//!   en contient), en largeur d'abord : les résultats proches arrivent en premier ;
//! - il ne suit pas les liens symboliques, saute les éléments cachés (sauf si
//!   l'affichage des fichiers cachés est actif), les dossiers techniques et les
//!   dossiers exclus dans les Préférences.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::fs_ops::{self, Entry};
use crate::natural::sort_key;
use crate::tags;

/// Chemin virtuel de la vue des résultats
const PREFIX: &str = "search:///";

/// Nombre maximal de résultats d'une recherche
pub const MAX_RESULTS: usize = 5000;

/// Dossiers techniques jamais parcourus
const SKIP: &[&str] = &["node_modules", "target", "__pycache__", "venv"];

/// Portée de la recherche, choisie sous le champ de recherche
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// Filtre la liste du dossier affiché (comportement d'origine)
    Folder,
    /// Le dossier affiché et tout son contenu
    Sub,
    /// Les dossiers racines des Préférences
    All,
}

impl Scope {
    pub fn key(self) -> &'static str {
        match self {
            Scope::Folder => "dossier",
            Scope::Sub => "sous-dossiers",
            Scope::All => "partout",
        }
    }

    pub fn from_key(s: &str) -> Scope {
        match s.trim() {
            "sous-dossiers" => Scope::Sub,
            "partout" => Scope::All,
            _ => Scope::Folder,
        }
    }
}

pub fn search_path() -> PathBuf {
    PathBuf::from(PREFIX)
}

pub fn is_search_path(p: &Path) -> bool {
    p.to_str() == Some(PREFIX)
}

/// Requête lue dans le champ : mots (tous présents dans le nom) et étiquettes (`#…`),
/// sans majuscules ni accents
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub words: Vec<String>,
    pub tags: Vec<String>,
}

impl Query {
    pub fn parse(s: &str) -> Query {
        let mut q = Query::default();
        for w in s.split_whitespace() {
            match w.strip_prefix('#') {
                Some(t) if !t.is_empty() => q.tags.push(sort_key(t)),
                Some(_) => {}
                None => q.words.push(sort_key(w)),
            }
        }
        q
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.tags.is_empty()
    }

    /// `key` : nom déjà passé par `sort_key` (comme `Entry::key`)
    pub fn name_ok(&self, key: &str) -> bool {
        self.words.iter().all(|w| key.contains(w.as_str()))
    }

    pub fn tags_ok(&self, tags: &[String]) -> bool {
        self.tags.iter().all(|w| tags.iter().any(|t| sort_key(t).contains(w.as_str())))
    }
}

/// Dossier exclu ? Nom comparé sans majuscules ni accents, avec ou sans sa
/// numérotation (« Calibre » exclut « 80. Calibre ») ; un chemin complet aussi
fn excluded(path: &Path, name: &str, exclude: &[String]) -> bool {
    if exclude.is_empty() {
        return false;
    }
    let full = sort_key(name);
    let short = sort_key(tags::strip_numbering(name).trim());
    let p = path.to_string_lossy();
    exclude.iter().any(|x| *x == full || *x == short || sort_key(&p) == *x)
}

/// Liste d'exclusions saisie dans les Préférences (séparée par des virgules)
pub fn parse_exclude(s: &str) -> Vec<String> {
    s.split(',').map(|x| sort_key(x.trim())).filter(|x| !x.is_empty()).collect()
}

/// Paquets envoyés au fil d'interface : assez gros pour ne pas le réveiller sans
/// cesse, assez fréquents pour que l'affichage suive
struct Batcher<'a> {
    tx: &'a Sender<Vec<Entry>>,
    buf: Vec<Entry>,
    last: Instant,
    sent: usize,
    ctx_wake: &'a (dyn Fn() + Send + Sync),
}

impl Batcher<'_> {
    fn push(&mut self, e: Entry) -> bool {
        self.buf.push(e);
        self.sent += 1;
        if self.buf.len() >= 200 || self.last.elapsed() > Duration::from_millis(120) {
            self.flush();
        }
        self.sent < MAX_RESULTS
    }

    fn flush(&mut self) {
        if !self.buf.is_empty() {
            let _ = self.tx.send(std::mem::take(&mut self.buf));
            (self.ctx_wake)();
        }
        self.last = Instant::now();
    }
}

/// Recherche (dans un fil). S'arrête quand `cancel` passe à vrai, ou après
/// `MAX_RESULTS` résultats. `seen` compte les éléments parcourus. La fin se
/// reconnaît à la fermeture du canal.
#[allow(clippy::too_many_arguments)]
pub fn run(
    roots: &[PathBuf],
    exclude: &[String],
    q: &Query,
    show_hidden: bool,
    cancel: &AtomicBool,
    seen: &AtomicUsize,
    tx: &Sender<Vec<Entry>>,
    wake: &(dyn Fn() + Send + Sync),
) {
    let mut out = Batcher { tx, buf: Vec::new(), last: Instant::now(), sent: 0, ctx_wake: wake };
    let mut done: HashSet<PathBuf> = HashSet::new();

    // 1. Étiquettes : l'index répond tout de suite
    if !q.tags.is_empty() {
        for (p, t) in tags::known_items() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            if !roots.iter().any(|r| p.starts_with(r)) || !q.tags_ok(&t) {
                continue;
            }
            let Some(e) = fs_ops::entry_for(&p) else { continue };
            if (show_hidden || !e.hidden) && q.name_ok(&e.key) && q.tags_ok(&e.tags) {
                done.insert(p);
                if !out.push(e) {
                    out.flush();
                    return;
                }
            }
        }
        out.flush();
    }

    // 2. Parcours des dossiers, en largeur d'abord
    let mut queue: VecDeque<PathBuf> = roots.iter().cloned().collect();
    while let Some(dir) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut reader = tags::DirReader::default();
        for item in rd.flatten() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            seen.fetch_add(1, Ordering::Relaxed);
            let name_os = item.file_name();
            let name = name_os.to_string_lossy();
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            let path = item.path();
            let Ok(ft) = item.file_type() else { continue };
            if ft.is_dir() && !SKIP.contains(&name.as_ref()) && !excluded(&path, &name, exclude) {
                queue.push_back(path.clone());
            }
            if !q.name_ok(&sort_key(&name)) || done.contains(&path) {
                continue;
            }
            if !q.tags.is_empty() && !q.tags_ok(&reader.read(&path)) {
                continue;
            }
            if let Some(e) = fs_ops::entry_for(&path) {
                if !out.push(e) {
                    break;
                }
            }
        }
        if out.sent >= MAX_RESULTS {
            break;
        }
    }
    out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requete() {
        let q = Query::parse("Facture  #Type/fact 2024 #");
        assert_eq!(q.words, vec!["facture".to_string(), "2024".to_string()]);
        assert_eq!(q.tags, vec!["type/fact".to_string()]);
        assert!(q.name_ok(&sort_key("2024-03 Facture Swisscom.pdf")));
        assert!(!q.name_ok(&sort_key("Facture 2023.pdf")));
        assert!(q.tags_ok(&["Type/Facture".to_string()]));
        assert!(!q.tags_ok(&["Type/Contrat".to_string()]));
        assert!(Query::parse("  ").is_empty());
        assert_eq!(Scope::from_key("partout"), Scope::All);
        assert_eq!(Scope::from_key(Scope::Sub.key()), Scope::Sub);
        assert!(is_search_path(&search_path()));
    }

    #[test]
    fn exclusions() {
        let x = parse_exclude("Calibre, 01. LogSidian ,, VaultRSE");
        assert!(excluded(Path::new("/k/80. Calibre"), "80. Calibre", &x));
        assert!(excluded(Path::new("/k/01. LogSidian"), "01. LogSidian", &x));
        assert!(excluded(Path::new("/k/VaultRSE"), "vaultrse", &x));
        assert!(!excluded(Path::new("/k/Calibres"), "Calibres", &x));
    }

    /// Parcours réel : sous-dossiers, fichiers cachés, dossiers exclus, étiquettes
    #[test]
    fn parcours() {
        let dir = std::env::temp_dir().join(format!("arbora-search-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for d in ["a/b", "Calibre/x", ".cache", "target"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in ["a/Facture 2024.pdf", "a/b/facture-été.txt", "Calibre/x/facture.epub", ".cache/facture", "target/facture.o", "a/autre.txt"] {
            fs::write(dir.join(f), "x").unwrap();
        }
        let go = |q: &str, hidden: bool| {
            let (tx, rx) = std::sync::mpsc::channel();
            let (c, s) = (AtomicBool::new(false), AtomicUsize::new(0));
            run(&[dir.clone()], &parse_exclude("Calibre"), &Query::parse(q), hidden, &c, &s, &tx, &|| {});
            drop(tx);
            let mut v: Vec<String> = rx.iter().flatten().map(|e| e.name).collect();
            v.sort();
            v
        };
        assert_eq!(go("facture", false), vec!["Facture 2024.pdf", "facture-été.txt"]);
        assert_eq!(go("FACTURE ete", false), vec!["facture-été.txt"]);
        assert!(go("facture", true).contains(&"facture".to_string()));
        // Étiquette : seulement si l'attribut est accepté par le dossier temporaire
        let f = dir.join("a/autre.txt");
        if tags::write(&f, &["Type/Facture".to_string()]).is_ok() {
            assert_eq!(go("#facture", false), vec!["autre.txt"]);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
