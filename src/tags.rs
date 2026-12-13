//! Étiquettes des fichiers et des dossiers.
//!
//! Les étiquettes voyagent avec le fichier, dans le format que d'autres programmes
//! lisent déjà :
//! - Linux : attribut étendu `user.xdg.tags`, liste séparée par des virgules
//!   (le format de Dolphin et de Baloo) ;
//! - Windows : flux NTFS alternatif du même nom et au même contenu.
//!
//! Là où le support ne garde rien (clé FAT ou exFAT, disque SharePoint monté par
//! rclone, macOS pour l'instant), les étiquettes restent dans un index local, dans le
//! dossier de données d'Arbora. Elles sont alors personnelles : rien n'est écrit sur
//! le disque partagé.
//!
//! Le même index retient aussi les fichiers étiquetés déjà vus, pour afficher tout
//! ce qui porte une étiquette sans parcourir le disque, et la couleur de chaque
//! étiquette (les 7 couleurs du Finder, 0 = sans couleur).
//!
//! Ce module n'utilise que la bibliothèque standard : il est lu depuis les fils de
//! lecture des dossiers et de copie, l'état commun est donc protégé par un verrou.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Nom de l'attribut étendu (Linux) et du flux NTFS (Windows)
pub const ATTR: &str = "user.xdg.tags";

/// Début du chemin virtuel d'une étiquette (« tag:///Examens »)
const PREFIX: &str = "tag:///";

/// Couleurs : 0 aucune, puis les 7 du Finder dans son ordre (1 gris, 2 vert,
/// 3 violet, 4 bleu, 5 jaune, 6 rouge, 7 orange), puis 8 de plus propres à Arbora
/// (8 rose, 9 turquoise, 10 brun, 11 vert foncé, 12 bleu foncé, 13 bordeaux,
/// 14 lilas, 15 anthracite). Les numéros 0 à 7 restent compatibles avec le Finder.
pub const COLORS: u8 = 16;

/// Une étiquette connue d'Arbora et sa couleur
#[derive(Clone, Debug, PartialEq)]
pub struct TagDef {
    pub name: String,
    pub color: u8,
}

// ---------------------------------------------------------------------------
// Format de l'attribut
// ---------------------------------------------------------------------------

/// Deux noms désignent-ils la même étiquette ? (sans tenir compte des majuscules)
pub fn same(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// L'étiquette `tag` fait-elle partie de `wanted` ? « Cours/1re » fait partie de « Cours ».
pub fn matches(tag: &str, wanted: &str) -> bool {
    if same(tag, wanted) {
        return true;
    }
    let (t, w) = (tag.to_lowercase(), wanted.to_lowercase());
    t.len() > w.len() && t.starts_with(&w) && t[w.len()..].starts_with('/')
}

/// Nom saisi nettoyé : sans virgule (séparateur du format), sans retour à la ligne,
/// espaces superflus retirés. `None` si rien ne reste.
pub fn clean_name(s: &str) -> Option<String> {
    let s: String = s.chars().map(|c| if c == ',' || c.is_control() { ' ' } else { c }).collect();
    let parts: Vec<&str> = s.split('/').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    let joined = parts.iter().map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("/");
    (!joined.is_empty()).then_some(joined)
}

/// Lit la valeur de l'attribut : « a,b , c » → [a, b, c], sans doublon
pub fn parse_attr(raw: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(raw);
    let mut v: Vec<String> = Vec::new();
    for part in text.split(',') {
        if let Some(n) = clean_name(part) {
            if !v.iter().any(|x| same(x, &n)) {
                v.push(n);
            }
        }
    }
    v
}

pub fn format_attr(tags: &[String]) -> String {
    tags.join(",")
}

/// Chemin virtuel affichant tout ce qui porte l'étiquette `name`
pub fn tag_path(name: &str) -> PathBuf {
    PathBuf::from(format!("{PREFIX}{name}"))
}

/// Étiquette d'un chemin virtuel « tag:///… »
pub fn tag_of_path(p: &Path) -> Option<String> {
    p.to_str()?.strip_prefix(PREFIX).filter(|n| !n.is_empty()).map(str::to_string)
}

pub fn is_tag_path(p: &Path) -> bool {
    tag_of_path(p).is_some()
}

// ---------------------------------------------------------------------------
// Accès au système : attribut étendu ou flux NTFS
// ---------------------------------------------------------------------------

enum NativeErr {
    /// Le support ne garde pas d'étiquettes : on passe par l'index local
    Unsupported,
    Other(io::Error),
}

#[cfg(target_os = "linux")]
mod native {
    use super::{NativeErr, ATTR};
    use std::ffi::CString;
    use std::io;
    use std::os::raw::{c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    // Fonctions de la glibc, déjà liée au programme : pas de crate en plus
    extern "C" {
        fn getxattr(path: *const c_char, name: *const c_char, value: *mut c_void, size: usize) -> isize;
        fn setxattr(path: *const c_char, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
        fn removexattr(path: *const c_char, name: *const c_char) -> c_int;
    }

    const ENODATA: i32 = 61;
    const ENOSYS: i32 = 38;
    const ENOTSUP: i32 = 95;
    const ERANGE: i32 = 34;

    fn cpath(p: &Path) -> Result<CString, NativeErr> {
        CString::new(p.as_os_str().as_bytes()).map_err(|_| NativeErr::Other(io::Error::from(io::ErrorKind::InvalidInput)))
    }

    fn cname() -> CString {
        CString::new(ATTR).unwrap()
    }

    fn err(e: io::Error) -> NativeErr {
        match e.raw_os_error() {
            Some(ENOTSUP) | Some(ENOSYS) => NativeErr::Unsupported,
            _ => NativeErr::Other(e),
        }
    }

    pub fn get(p: &Path) -> Result<Option<Vec<u8>>, NativeErr> {
        let (path, name) = (cpath(p)?, cname());
        // Deux essais : la valeur peut grandir entre la mesure et la lecture
        for _ in 0..2 {
            let n = unsafe { getxattr(path.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0) };
            if n < 0 {
                let e = io::Error::last_os_error();
                return match e.raw_os_error() {
                    Some(ENODATA) => Ok(None),
                    _ => Err(err(e)),
                };
            }
            let mut buf = vec![0u8; n as usize];
            let m = unsafe { getxattr(path.as_ptr(), name.as_ptr(), buf.as_mut_ptr() as *mut c_void, buf.len()) };
            if m >= 0 {
                buf.truncate(m as usize);
                return Ok(Some(buf));
            }
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(ERANGE) => continue,
                Some(ENODATA) => return Ok(None),
                _ => return Err(err(e)),
            }
        }
        Ok(None)
    }

    pub fn set(p: &Path, value: &[u8]) -> Result<(), NativeErr> {
        let (path, name) = (cpath(p)?, cname());
        let r = unsafe { setxattr(path.as_ptr(), name.as_ptr(), value.as_ptr() as *const c_void, value.len(), 0) };
        if r == 0 {
            Ok(())
        } else {
            Err(err(io::Error::last_os_error()))
        }
    }

    pub fn remove(p: &Path) -> Result<(), NativeErr> {
        let (path, name) = (cpath(p)?, cname());
        let r = unsafe { removexattr(path.as_ptr(), name.as_ptr()) };
        if r == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(ENODATA) => Ok(()),
            _ => Err(err(e)),
        }
    }
}

#[cfg(windows)]
mod native {
    use super::{NativeErr, ATTR};
    use std::ffi::OsString;
    use std::fs;
    use std::io;
    use std::path::Path;

    // Codes d'erreur Windows : nom refusé (FAT, exFAT) et fonction non prise en charge
    const INVALID_NAME: i32 = 123;
    const NOT_SUPPORTED: i32 = 50;

    fn stream(p: &Path) -> OsString {
        let mut s = p.as_os_str().to_owned();
        s.push(":");
        s.push(ATTR);
        s
    }

    fn err(e: io::Error) -> NativeErr {
        match e.raw_os_error() {
            Some(INVALID_NAME) | Some(NOT_SUPPORTED) => NativeErr::Unsupported,
            _ => NativeErr::Other(e),
        }
    }

    pub fn get(p: &Path) -> Result<Option<Vec<u8>>, NativeErr> {
        match fs::read(stream(p)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(err(e)),
        }
    }

    /// Écrire un flux change la date de modification du fichier sous NTFS :
    /// on la remet, pour que le tri par date ne bouge pas
    fn keep_mtime(p: &Path, f: impl FnOnce() -> io::Result<()>) -> Result<(), NativeErr> {
        let before = fs::metadata(p).ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok());
        f().map_err(err)?;
        if let Some(t) = before {
            if let Ok(file) = fs::OpenOptions::new().write(true).open(p) {
                let _ = file.set_modified(t);
            }
        }
        Ok(())
    }

    pub fn set(p: &Path, value: &[u8]) -> Result<(), NativeErr> {
        keep_mtime(p, || fs::write(stream(p), value))
    }

    pub fn remove(p: &Path) -> Result<(), NativeErr> {
        if let Ok(None) = get(p) {
            return Ok(());
        }
        keep_mtime(p, || fs::remove_file(stream(p)))
    }
}

/// Autres systèmes (macOS pour l'instant) : index local seulement
#[cfg(not(any(target_os = "linux", windows)))]
mod native {
    use super::NativeErr;
    use std::path::Path;

    pub fn get(_p: &Path) -> Result<Option<Vec<u8>>, NativeErr> {
        Err(NativeErr::Unsupported)
    }
    pub fn set(_p: &Path, _v: &[u8]) -> Result<(), NativeErr> {
        Err(NativeErr::Unsupported)
    }
    pub fn remove(_p: &Path) -> Result<(), NativeErr> {
        Err(NativeErr::Unsupported)
    }
}

// ---------------------------------------------------------------------------
// Index local
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Store {
    /// Fichier de l'index (vide pendant les tests)
    file: Option<PathBuf>,
    defs: Vec<TagDef>,
    /// Étiquettes gardées seulement ici : le support n'accepte pas d'attribut
    local: HashMap<PathBuf, Vec<String>>,
    /// Fichiers étiquetés déjà vus (attribut sur le disque), pour la vue par étiquette
    known: HashMap<PathBuf, Vec<String>>,
    /// Étiquettes masquées : absentes de la barre latérale et du dialogue,
    /// mais laissées sur les fichiers
    hidden: Vec<String>,
    /// Facettes repliées dans la barre latérale (« Type », « Organisme »…)
    collapsed: Vec<String>,
    /// Dossiers parcourus en plus de l'index pour renommer ou supprimer
    roots: Vec<PathBuf>,
    /// Étiquettes de statut déjà créées une fois (ligne `S`) : supprimées ensuite,
    /// elles ne reviennent pas
    defaults_done: bool,
    /// Règles du fichier personnel (vocabulaire, mots-clés pour les suggestions)
    rules: Vec<Rule>,
    /// Changement de `known` pas encore écrit (on regroupe les écritures)
    dirty: bool,
    saved: Option<Instant>,
}

fn store() -> MutexGuard<'static, Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    // Un fil qui a paniqué ne doit pas bloquer les étiquettes
    S.get_or_init(|| Mutex::new(Store::default())).lock().unwrap_or_else(|e| e.into_inner())
}

impl Store {
    fn parse(&mut self, text: &str) {
        for line in text.lines() {
            let mut f = line.splitn(3, '\t');
            let (kind, a, b) = (f.next().unwrap_or(""), f.next().unwrap_or(""), f.next().unwrap_or(""));
            match kind {
                "D" => {
                    if let Some(name) = clean_name(a) {
                        let color = b.trim().parse::<u8>().unwrap_or(0).min(COLORS - 1);
                        self.define(&name, Some(color));
                    }
                }
                "H" => {
                    if let Some(name) = clean_name(a) {
                        if !self.hidden.iter().any(|h| same(h, &name)) {
                            self.hidden.push(name);
                        }
                    }
                }
                "S" => self.defaults_done = true,
                "C" if !a.is_empty() => {
                    if !self.collapsed.iter().any(|c| same(c, a)) {
                        self.collapsed.push(a.to_string());
                    }
                }
                "R" if !a.is_empty() => {
                    let p = PathBuf::from(a);
                    if !self.roots.contains(&p) {
                        self.roots.push(p);
                    }
                }
                "L" | "K" if !a.is_empty() => {
                    let tags = parse_attr(b.as_bytes());
                    if !tags.is_empty() {
                        let map = if kind == "L" { &mut self.local } else { &mut self.known };
                        map.insert(PathBuf::from(a), tags);
                    }
                }
                _ => {}
            }
        }
    }

    fn serialize(&self) -> String {
        let mut s = String::from(
            "# Étiquettes d'Arbora : D nom couleur, H masquée, R dossier à parcourir, L étiquettes gardées ici, K fichiers vus\n",
        );
        for d in &self.defs {
            s.push_str(&format!("D\t{}\t{}\n", d.name, d.color));
        }
        if self.defaults_done {
            s.push_str("S\tstatuts\n");
        }
        for h in &self.hidden {
            s.push_str(&format!("H\t{h}\n"));
        }
        for c in &self.collapsed {
            s.push_str(&format!("C\t{c}\n"));
        }
        for r in &self.roots {
            let r = r.to_string_lossy();
            if !r.contains(['\t', '\n', '\r']) {
                s.push_str(&format!("R\t{r}\n"));
            }
        }
        for (kind, map) in [("L", &self.local), ("K", &self.known)] {
            let mut v: Vec<_> = map.iter().collect();
            v.sort_by(|a, b| a.0.cmp(b.0));
            for (p, tags) in v {
                let p = p.to_string_lossy();
                // Un chemin avec tabulation ou retour à la ligne casserait le format
                if !p.contains(['\t', '\n', '\r']) {
                    s.push_str(&format!("{kind}\t{p}\t{}\n", format_attr(tags)));
                }
            }
        }
        s
    }

    fn save(&mut self) {
        // Toute modification passe par ici : l'interface sait qu'il faut reconstruire
        // ses listes (barre latérale, couleurs des pastilles)
        GEN.fetch_add(1, Ordering::Relaxed);
        self.dirty = false;
        self.saved = Some(Instant::now());
        let Some(f) = self.file.clone() else { return };
        if let Some(d) = f.parent() {
            let _ = fs::create_dir_all(d);
        }
        // Écrit à côté puis renommé : un arrêt brutal ne laisse pas un index à moitié
        let tmp = f.with_extension("tmp");
        if fs::write(&tmp, self.serialize()).is_ok() {
            let _ = fs::rename(&tmp, &f);
        }
    }

    /// Ajoute l'étiquette à la liste connue ; `color` la change si elle existe déjà
    fn define(&mut self, name: &str, color: Option<u8>) -> bool {
        if let Some(d) = self.defs.iter_mut().find(|d| same(&d.name, name)) {
            match color {
                Some(c) if c != d.color => {
                    d.color = c;
                    true
                }
                _ => false,
            }
        } else {
            self.defs.push(TagDef { name: name.to_string(), color: color.unwrap_or(0) });
            true
        }
    }

    /// Étiquettes vues sur le disque : retenues pour la vue par étiquette
    fn note_known(&mut self, p: &Path, tags: &[String]) {
        let mut changed = false;
        for t in tags {
            changed |= self.define(t, None);
        }
        if tags.is_empty() {
            changed |= self.known.remove(p).is_some();
        } else if self.known.get(p).map(|v| v.as_slice()) != Some(tags) {
            self.known.insert(p.to_path_buf(), tags.to_vec());
            changed = true;
        }
        self.dirty |= changed;
    }

    fn find(&self, name: &str) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self
            .local
            .iter()
            .chain(self.known.iter())
            .filter(|(_, tags)| tags.iter().any(|t| matches(t, name)))
            .map(|(p, _)| p.clone())
            .collect();
        v.sort();
        v.dedup();
        v
    }

    /// Suit un renommage ou un déplacement, contenu des dossiers compris
    fn moved(&mut self, from: &Path, to: &Path) -> bool {
        let mut changed = false;
        for map in [&mut self.local, &mut self.known] {
            let keys: Vec<PathBuf> = map.keys().filter(|p| p.starts_with(from)).cloned().collect();
            for k in keys {
                let rest = k.strip_prefix(from).map(Path::to_path_buf).unwrap_or_default();
                let dst = if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) };
                if let Some(v) = map.remove(&k) {
                    map.insert(dst, v);
                    changed = true;
                }
            }
        }
        changed
    }
}

// ---------------------------------------------------------------------------
// Fonctions publiques
// ---------------------------------------------------------------------------

/// Charge l'index au démarrage. `file` : ~/.local/share/arbora/etiquettes
pub fn init(file: Option<PathBuf>) {
    let text = file.as_ref().and_then(|f| fs::read_to_string(f).ok()).unwrap_or_default();
    let mut s = store();
    s.file = file;
    s.parse(&text);
    GEN.fetch_add(1, Ordering::Relaxed);
}

/// Numéro de version des étiquettes : change à chaque modification. L'interface
/// garde ses listes tant qu'il ne bouge pas (rien à recalculer à chaque image).
static GEN: AtomicU64 = AtomicU64::new(1);

pub fn generation() -> u64 {
    GEN.load(Ordering::Relaxed)
}

/// Couleur de la pastille d'une étiquette, ou `None` si elle est masquée.
/// Appelée pour chaque élément affiché à chaque image : table gardée par fil et
/// reconstruite seulement quand les étiquettes changent, sans verrou ni allocation
/// dans le cas courant.
pub fn dot_color(name: &str) -> Option<u8> {
    use std::cell::RefCell;
    thread_local! {
        static CACHE: RefCell<(u64, HashMap<String, Option<u8>>)> = RefCell::new((0, HashMap::new()));
    }
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        let g = generation();
        if c.0 != g {
            let s = store();
            let mut m = HashMap::new();
            for d in &s.defs {
                let v = (!s.hidden.iter().any(|h| same(h, &d.name))).then_some(d.color);
                m.insert(d.name.clone(), v);
                m.insert(d.name.to_lowercase(), v);
            }
            *c = (g, m);
        }
        match c.1.get(name) {
            Some(v) => *v,
            None => c.1.get(&name.to_lowercase()).copied().unwrap_or(Some(0)),
        }
    })
}

/// Facette d'une étiquette : « Type » pour « Type/Facture », vide sans « / »
pub fn facet_of(name: &str) -> &str {
    name.split_once('/').map_or("", |(f, _)| f)
}

pub fn is_collapsed(facet: &str) -> bool {
    store().collapsed.iter().any(|c| same(c, facet))
}

/// Replie ou déplie une facette dans la barre latérale (retenu d'une fois à l'autre)
pub fn toggle_collapsed(facet: &str) {
    let mut s = store();
    if s.collapsed.iter().any(|c| same(c, facet)) {
        s.collapsed.retain(|c| !same(c, facet));
    } else {
        s.collapsed.push(facet.to_string());
    }
    s.save();
}

/// Un groupe de la barre latérale : une facette et ses étiquettes
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// Vide pour les étiquettes sans facette
    pub facet: String,
    pub collapsed: bool,
    /// Nom complet, nom affiché (sans la facette), couleur
    pub tags: Vec<(String, String, u8)>,
}

/// Groupes de la barre latérale. Le statut vient en premier, dans l'ordre du travail
/// (`status_order`), puis les autres facettes par ordre alphabétique, puis les
/// étiquettes sans facette.
pub fn sidebar_groups(defs: &[TagDef], status_order: &[&str], collapsed: &[String]) -> Vec<Group> {
    let status = status_order.first().map(|n| facet_of(n)).unwrap_or("");
    let mut groups: Vec<Group> = Vec::new();
    for d in defs {
        let facet = facet_of(&d.name);
        let short = if facet.is_empty() { d.name.clone() } else { d.name[facet.len() + 1..].to_string() };
        let i = match groups.iter().position(|g| same(&g.facet, facet)) {
            Some(i) => i,
            None => {
                let c = !facet.is_empty() && collapsed.iter().any(|c| same(c, facet));
                groups.push(Group { facet: facet.to_string(), collapsed: c, tags: Vec::new() });
                groups.len() - 1
            }
        };
        groups[i].tags.push((d.name.clone(), short, d.color));
    }
    let rank = |g: &Group| -> (u8, String) {
        if !status.is_empty() && same(&g.facet, status) {
            (0, String::new())
        } else if g.facet.is_empty() {
            (2, String::new())
        } else {
            (1, g.facet.to_lowercase())
        }
    };
    groups.sort_by_key(|g| rank(g));
    for g in &mut groups {
        if !status.is_empty() && same(&g.facet, status) {
            // Ordre du travail : À traiter, En attente, Fait… ; les autres ensuite
            let pos = |n: &str| status_order.iter().position(|s| same(s, n)).unwrap_or(usize::MAX);
            g.tags.sort_by(|a, b| pos(&a.0).cmp(&pos(&b.0)).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
        } else {
            g.tags.sort_by_key(|t| t.1.to_lowercase());
        }
    }
    groups
}

/// Facettes repliées (pour `sidebar_groups`)
pub fn collapsed_facets() -> Vec<String> {
    store().collapsed.clone()
}

/// Étiquettes de statut livrées avec Arbora (À traiter, En attente…), créées au
/// premier démarrage seulement, dans la langue de l'interface
pub fn ensure_defaults(list: &[(&str, u8)]) {
    let mut s = store();
    if s.defaults_done {
        return;
    }
    for (name, color) in list {
        if !s.defs.iter().any(|d| same(&d.name, name)) {
            s.defs.push(TagDef { name: name.to_string(), color: *color });
        }
    }
    s.defaults_done = true;
    s.save();
}

// ---------------------------------------------------------------------------
// Fichier de règles personnel
// ---------------------------------------------------------------------------

/// Une règle : l'étiquette, sa couleur de départ, les mots qui la suggèrent
/// (nom du fichier, texte du document) et les noms de dossiers qui la suggèrent
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    pub name: String,
    pub color: Option<u8>,
    pub words: Vec<String>,
    pub folders: Vec<String>,
}

/// Couleur écrite en toutes lettres : français, anglais, allemand, italien
pub fn color_from_name(s: &str) -> Option<u8> {
    let k: String = s.trim().to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    Some(match k.as_str() {
        "aucune" | "none" | "keine" | "nessuno" | "nessuna" | "" => 0,
        "gris" | "grey" | "gray" | "grau" | "grigio" => 1,
        "vert" | "green" | "grün" | "grun" | "verde" => 2,
        "violet" | "purple" | "violett" | "viola" => 3,
        "bleu" | "blue" | "blau" | "blu" => 4,
        "jaune" | "yellow" | "gelb" | "giallo" => 5,
        "rouge" | "red" | "rot" | "rosso" => 6,
        "orange" | "arancione" => 7,
        "rose" | "pink" | "rosa" => 8,
        "turquoise" | "teal" | "türkis" | "turkis" | "turchese" => 9,
        "brun" | "marron" | "brown" | "braun" | "marrone" => 10,
        "vertfonce" | "vertfoncé" | "darkgreen" | "dunkelgrün" | "dunkelgrun" | "verdescuro" => 11,
        "bleufonce" | "bleufoncé" | "darkblue" | "dunkelblau" | "bluscuro" => 12,
        "bordeaux" | "burgundy" | "weinrot" | "bordò" | "bordo" => 13,
        "lilas" | "lilac" | "flieder" | "lilla" => 14,
        "anthracite" | "charcoal" | "anthrazit" | "antracite" => 15,
        _ => return None,
    })
}

/// Lit le fichier de règles :
///
/// ```text
/// [Type/Facture]
/// couleur = aucune
/// mots = facture, rechnung, IBAN
/// dossiers = Factures
/// ```
///
/// Les lignes vides et celles qui commencent par « # » sont ignorées.
pub fn parse_rules(text: &str) -> Vec<Rule> {
    let mut v: Vec<Rule> = Vec::new();
    let list = |s: &str| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect::<Vec<_>>();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        if let Some(name) = l.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
            if let Some(name) = clean_name(name) {
                v.push(Rule { name, ..Rule::default() });
            }
            continue;
        }
        let (Some(r), Some((key, val))) = (v.last_mut(), l.split_once('=')) else { continue };
        match key.trim().to_lowercase().as_str() {
            "couleur" | "color" | "farbe" | "colore" => r.color = color_from_name(val),
            "mots" | "words" | "wörter" | "parole" => r.words.extend(list(val)),
            "dossiers" | "folders" | "ordner" | "cartelle" => r.folders.extend(list(val)),
            _ => {}
        }
    }
    v
}

/// Charge le fichier de règles (~/.config/arbora/etiquettes-regles) : ses étiquettes
/// entrent dans la liste. La couleur n'est donnée qu'à une étiquette nouvelle :
/// celle choisie ensuite dans Arbora n'est pas écrasée à chaque démarrage.
pub fn load_rules(file: Option<PathBuf>) {
    let text = file.and_then(|f| fs::read_to_string(f).ok()).unwrap_or_default();
    let rules = parse_rules(&text);
    let mut s = store();
    let mut changed = false;
    for r in &rules {
        if !s.defs.iter().any(|d| same(&d.name, &r.name)) {
            s.defs.push(TagDef { name: r.name.clone(), color: r.color.unwrap_or(0) });
            changed = true;
        }
    }
    s.rules = rules;
    if changed {
        s.save();
    }
}

/// Règles chargées (pour « Suggérer des étiquettes »)
pub fn rules() -> Vec<Rule> {
    store().rules.clone()
}

// ---------------------------------------------------------------------------
// Suggestions
// ---------------------------------------------------------------------------

/// Texte comparable : minuscules, sans accents (« Impôts » → « impots »)
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => out.push('a'),
            'ç' | 'Ç' => out.push('c'),
            'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => out.push('e'),
            'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => out.push('i'),
            'ñ' | 'Ñ' => out.push('n'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' => out.push('o'),
            'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => out.push('u'),
            'ÿ' | 'Ÿ' => out.push('y'),
            'œ' | 'Œ' => out.push_str("oe"),
            'æ' | 'Æ' => out.push_str("ae"),
            'ß' => out.push_str("ss"),
            // Apostrophe typographique : « d’impôt » comme « d'impôt »
            '’' => out.push('\''),
            c if c.is_ascii() => out.push(c.to_ascii_lowercase()),
            c => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// Nom de dossier sans sa numérotation : « 01.02. Impots » → « Impots »,
/// « 05-Raiffeisen » → « Raiffeisen »
pub fn strip_numbering(name: &str) -> &str {
    let t = name.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-' | '_' | ' '));
    // Un nom fait seulement de chiffres (« 2024 ») reste tel quel
    if t.is_empty() {
        name
    } else {
        t
    }
}

/// `needle` est-il dans `hay` comme mot entier (ou suite de mots) ?
fn has_word(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let mut from = 0;
    while let Some(i) = hay[from..].find(needle) {
        let start = from + i;
        let end = start + needle.len();
        let before = hay[..start].chars().next_back().map_or(true, |c| !c.is_alphanumeric());
        let after = hay[end..].chars().next().map_or(true, |c| !c.is_alphanumeric());
        if before && after {
            return true;
        }
        from = start + needle[..].chars().next().map_or(1, |c| c.len_utf8());
    }
    false
}

/// Un sigle (« PV », « CPJU », « IBAN ») ne se cherche qu'en majuscules : « ser »
/// ou « plt » au milieu d'une phrase ne doivent pas le déclencher
fn is_acronym(w: &str) -> bool {
    w.chars().count() >= 2 && w.chars().any(|c| c.is_alphabetic()) && !w.chars().any(|c| c.is_lowercase())
}

/// Pourquoi une étiquette est suggérée
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    /// Le fichier est dans un dossier de ce nom
    Folder(String),
    /// Le mot est dans le nom du fichier
    Name(String),
    /// Le mot est dans le texte du document
    Text(String),
}

/// Une étiquette proposée pour un fichier
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub tag: String,
    pub score: u32,
    pub why: Why,
    /// Cochée d'avance dans la fenêtre de vérification
    pub checked: bool,
}

/// Facettes dont un fichier ne porte en principe qu'une étiquette : seule la mieux
/// placée est cochée d'avance, les autres sont proposées sans être cochées
fn exclusive_facet(facet: &str) -> bool {
    matches!(fold(facet).as_str(), "type" | "typ" | "tipo")
}

/// Étiquettes suggérées pour un fichier, d'après le fichier de règles.
/// Dossier : 3 points ; nom du fichier : 2 ; texte du document : 1 par mot (3 au plus).
/// `existing` : étiquettes déjà posées (pas reproposées). `text` : texte du document,
/// s'il a pu être lu. Les étiquettes masquées ne sont pas proposées.
pub fn suggest(path: &Path, text: Option<&str>, rules: &[Rule], existing: &[String], hidden: &[String]) -> Vec<Suggestion> {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    // Séparateurs courants des noms de fichiers changés en espaces
    let name_raw: String = stem.chars().map(|c| if matches!(c, '_' | '-' | '.' | '+') { ' ' } else { c }).collect();
    let name_f = fold(&name_raw);
    let text_f = text.map(fold);
    let dirs: Vec<String> = path
        .parent()
        .map(|p| p.components().filter_map(|c| c.as_os_str().to_str()).map(|n| fold(strip_numbering(n).trim())).collect())
        .unwrap_or_default();

    let mut out: Vec<Suggestion> = Vec::new();
    for r in rules {
        if existing.iter().any(|t| same(t, &r.name)) || hidden.iter().any(|h| same(h, &r.name)) {
            continue;
        }
        let mut score = 0;
        let mut why: Option<Why> = None;
        if let Some(f) = r.folders.iter().find(|f| dirs.iter().any(|d| *d == fold(f.trim()))) {
            score += 3;
            why = Some(Why::Folder(f.clone()));
        }
        let hit = |w: &str, hay_raw: &str, hay_f: &str| {
            if is_acronym(w) {
                has_word(hay_raw, w)
            } else {
                has_word(hay_f, &fold(w))
            }
        };
        if let Some(w) = r.words.iter().find(|w| hit(w, &name_raw, &name_f)) {
            score += 2;
            why.get_or_insert(Why::Name(w.clone()));
        }
        if let (Some(raw), Some(tf)) = (text, &text_f) {
            let found: Vec<&String> = r.words.iter().filter(|w| hit(w, raw, tf)).take(3).collect();
            if let Some(w) = found.first() {
                score += found.len() as u32;
                why.get_or_insert(Why::Text((*w).clone()));
            }
        }
        if let Some(why) = why {
            out.push(Suggestion { tag: r.name.clone(), score, why, checked: true });
        }
    }
    // Facette exclusive (Type) : seule la meilleure est cochée
    let best: HashMap<String, u32> = out.iter().filter(|s| exclusive_facet(facet_of(&s.tag))).fold(HashMap::new(), |mut m, s| {
        let e = m.entry(fold(facet_of(&s.tag))).or_insert(0);
        *e = (*e).max(s.score);
        m
    });
    for s in &mut out {
        let f = facet_of(&s.tag);
        if exclusive_facet(f) {
            s.checked = best.get(&fold(f)).map_or(true, |b| s.score >= *b);
        }
    }
    out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.tag.cmp(&b.tag)));
    out
}

/// Éléments à étiqueter : ceux choisis, puis, si `recursive`, tout le contenu des
/// dossiers choisis (fichiers et sous-dossiers, sans les éléments cachés ni les
/// dossiers techniques), sans suivre les liens. `max` limite le nombre.
pub fn items_under(paths: &[PathBuf], recursive: bool, max: usize, cancel: &AtomicBool) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = paths.to_vec();
    if !recursive {
        return out;
    }
    let mut stack: Vec<PathBuf> = paths.iter().filter(|p| p.is_dir()).cloned().collect();
    while let Some(dir) = stack.pop() {
        if out.len() >= max || cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    out.push(e.path());
                    if !SKIP.contains(&name.as_ref()) {
                        stack.push(e.path());
                    }
                }
                Ok(t) if t.is_file() => out.push(e.path()),
                _ => {}
            }
        }
    }
    out.truncate(max);
    out
}

/// Ajoute `add` et retire `remove` sur chaque élément (dans un fil). Les autres
/// étiquettes des éléments ne bougent pas. Renvoie les étiquettes d'avant (Ctrl+Z).
pub fn edit_many(items: &[PathBuf], add: &[String], remove: &[String], cancel: &AtomicBool, done: &AtomicUsize) -> Applied {
    let mut r = Applied::default();
    for p in items {
        if cancel.load(Ordering::Relaxed) {
            r.cancelled = true;
            break;
        }
        done.fetch_add(1, Ordering::Relaxed);
        let before = read(p);
        let mut next: Vec<String> = before.iter().filter(|t| !remove.iter().any(|x| same(x, t))).cloned().collect();
        for a in add {
            if !next.iter().any(|t| same(t, a)) {
                next.push(a.clone());
            }
        }
        if next != before {
            match write(p, &next) {
                Ok(()) => r.items.push((p.clone(), before)),
                Err(e) => r.errors.push(format!("{} : {e}", p.display())),
            }
        }
    }
    r
}

/// Fichiers à analyser : les fichiers choisis, et le contenu des dossiers choisis
/// (sous-dossiers compris, sans les éléments cachés). `max` limite le nombre.
pub fn files_under(paths: &[PathBuf], max: usize, cancel: &AtomicBool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack: Vec<PathBuf> = Vec::new();
    for p in paths {
        if p.is_dir() {
            stack.push(p.clone());
        } else {
            out.push(p.clone());
        }
    }
    while let Some(dir) = stack.pop() {
        if out.len() >= max || cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    if !SKIP.contains(&name.as_ref()) {
                        stack.push(e.path());
                    }
                }
                Ok(t) if t.is_file() => out.push(e.path()),
                _ => {}
            }
        }
    }
    out.truncate(max);
    out.sort();
    out
}

/// Tous les éléments étiquetés connus (index local et fichiers vus), pour la recherche
pub fn known_items() -> Vec<(PathBuf, Vec<String>)> {
    let s = store();
    let mut v: Vec<(PathBuf, Vec<String>)> = s.local.iter().chain(s.known.iter()).map(|(p, t)| (p.clone(), t.clone())).collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v.dedup_by(|a, b| a.0 == b.0);
    v
}

/// Étiquettes masquées (pour `suggest`, appelé hors du fil d'interface)
pub fn hidden_list() -> Vec<String> {
    store().hidden.clone()
}

/// Écrit les fichiers vus récemment, au plus toutes les deux secondes.
/// Appelé à chaque image : ne coûte rien quand il n'y a rien à faire.
pub fn save_if_dirty() {
    let mut s = store();
    if s.dirty && s.saved.map_or(true, |t| t.elapsed() > Duration::from_secs(2)) {
        s.save();
    }
}

/// Étiquettes d'un fichier ou d'un dossier
pub fn read(p: &Path) -> Vec<String> {
    DirReader::default().read(p)
}

/// Lecture des étiquettes de tout un dossier : si le support n'a pas d'attributs
/// étendus, on ne les redemande pas pour chaque fichier
#[derive(Default)]
pub struct DirReader {
    no_native: bool,
}

impl DirReader {
    pub fn read(&mut self, p: &Path) -> Vec<String> {
        if !self.no_native {
            match native::get(p) {
                Ok(Some(raw)) => {
                    let tags = parse_attr(&raw);
                    if !tags.is_empty() {
                        store().note_known(p, &tags);
                        return tags;
                    }
                }
                Ok(None) => {}
                Err(NativeErr::Unsupported) => self.no_native = true,
                Err(NativeErr::Other(_)) => {}
            }
        }
        let mut s = store();
        if !self.no_native && s.known.contains_key(p) {
            // Étiquettes retirées par un autre programme
            s.note_known(p, &[]);
        }
        s.local.get(p).cloned().unwrap_or_default()
    }
}

/// Remplace les étiquettes d'un élément. Sur un support sans attributs étendus,
/// elles vont dans l'index local.
pub fn write(p: &Path, tags: &[String]) -> Result<(), String> {
    let r = if tags.is_empty() { native::remove(p) } else { native::set(p, format_attr(tags).as_bytes()) };
    let mut s = store();
    for t in tags {
        s.define(t, None);
    }
    match r {
        Ok(()) => {
            s.local.remove(p);
            s.note_known(p, tags);
        }
        Err(NativeErr::Unsupported) => {
            if tags.is_empty() {
                s.local.remove(p);
            } else {
                s.local.insert(p.to_path_buf(), tags.to_vec());
            }
        }
        // Disque débranché : les étiquettes gardées dans l'index se changent quand même
        Err(NativeErr::Other(_)) if s.local.contains_key(p) && fs::symlink_metadata(p).is_err() => {
            if tags.is_empty() {
                s.local.remove(p);
            } else {
                s.local.insert(p.to_path_buf(), tags.to_vec());
            }
        }
        Err(NativeErr::Other(e)) => return Err(e.to_string()),
    }
    // Les étiquettes locales n'existent qu'ici : écrites tout de suite
    s.save();
    Ok(())
}

/// Copie (dans le fil de copie) : les étiquettes suivent le fichier, même vers un
/// support sans attributs étendus
pub fn copy(src: &Path, dst: &Path) {
    let tags = read(src);
    if !tags.is_empty() {
        let _ = write(dst, &tags);
    }
}

/// Renommage ou déplacement fait par Arbora : l'index suit
pub fn moved(from: &Path, to: &Path) {
    let mut s = store();
    if s.moved(from, to) {
        s.save();
    }
}

/// Élément disparu (supprimé, mis à la corbeille hors d'Arbora) : retiré des fichiers
/// vus. Les étiquettes locales sont gardées : un disque débranché revient plus tard.
pub fn forget_known(p: &Path) {
    let mut s = store();
    if s.known.remove(p).is_some() {
        s.dirty = true;
    }
}

/// Tout ce qui porte l'étiquette (ou une de ses sous-étiquettes « nom/… »)
pub fn find(name: &str) -> Vec<PathBuf> {
    store().find(name)
}

/// Étiquettes connues, triées par nom
pub fn defs() -> Vec<TagDef> {
    let mut v = store().defs.clone();
    v.sort_by_key(|d| d.name.to_lowercase());
    v
}

/// Couleur d'une étiquette (0 si inconnue ou sans couleur)
pub fn color_of(name: &str) -> u8 {
    store().defs.iter().find(|d| same(&d.name, name)).map_or(0, |d| d.color)
}

/// Crée l'étiquette si besoin et règle sa couleur
pub fn set_color(name: &str, color: u8) {
    let mut s = store();
    if s.define(name, Some(color.min(COLORS - 1))) {
        s.save();
    }
}

/// Étiquettes à montrer : barre latérale, dialogue, pastilles
pub fn visible_defs() -> Vec<TagDef> {
    let hidden = store().hidden.clone();
    defs().into_iter().filter(|d| !hidden.iter().any(|h| same(h, &d.name))).collect()
}

pub fn is_hidden(name: &str) -> bool {
    store().hidden.iter().any(|h| same(h, name))
}

/// Masquer seulement : l'étiquette disparaît d'Arbora, les fichiers la gardent
pub fn set_hidden(name: &str, hide: bool) {
    let mut s = store();
    s.hidden.retain(|h| !same(h, name));
    if hide {
        s.hidden.push(name.to_string());
    }
    s.save();
}

/// Nombre d'éléments connus par étiquette (clé en minuscules)
pub fn counts() -> HashMap<String, usize> {
    let s = store();
    let mut c: HashMap<String, usize> = HashMap::new();
    for tags in s.local.values().chain(s.known.values()) {
        for t in tags {
            *c.entry(t.to_lowercase()).or_default() += 1;
        }
    }
    c
}

/// Dossiers retenus pour la recherche complète
pub fn scan_roots() -> Vec<PathBuf> {
    store().roots.clone()
}

pub fn set_scan_roots(v: &[PathBuf]) {
    let mut s = store();
    if s.roots != v {
        s.roots = v.to_vec();
        s.save();
    }
}

// ---------------------------------------------------------------------------
// Renommer, fusionner, supprimer
// ---------------------------------------------------------------------------

/// Opération sur une étiquette, appliquée à tous les éléments qui la portent
#[derive(Clone, Debug, PartialEq)]
pub enum TagOp {
    Delete(String),
    /// Renommer ; si le nouveau nom existe déjà, c'est une fusion.
    /// Les sous-étiquettes suivent : « Cours/1re » devient « École/1re ».
    Rename(String, String),
}

impl TagOp {
    pub fn name(&self) -> &str {
        match self {
            TagOp::Delete(n) | TagOp::Rename(n, _) => n,
        }
    }

    /// Nouveau nom d'une étiquette, ou `None` si elle disparaît
    fn map_one(&self, t: &str) -> Option<String> {
        match self {
            TagOp::Delete(n) => (!same(t, n)).then(|| t.to_string()),
            TagOp::Rename(from, to) => {
                if same(t, from) {
                    Some(to.clone())
                } else if matches(t, from) {
                    // La suite « /1re » est gardée telle quelle
                    let rest: String = t.chars().skip(from.chars().count()).collect();
                    Some(format!("{to}{rest}"))
                } else {
                    Some(t.to_string())
                }
            }
        }
    }

    /// L'opération change-t-elle ces étiquettes ?
    pub fn concerns(&self, tags: &[String]) -> bool {
        tags.iter().any(|t| match self {
            TagOp::Delete(n) => same(t, n),
            TagOp::Rename(from, _) => matches(t, from),
        })
    }

    /// Étiquettes après l'opération, sans doublon (fusion)
    pub fn apply_to(&self, tags: &[String]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for t in tags.iter().filter_map(|t| self.map_one(t)) {
            if !out.iter().any(|x| same(x, &t)) {
                out.push(t);
            }
        }
        out
    }
}

/// Éléments concernés d'après l'index : réponse immédiate
pub fn indexed(op: &TagOp) -> Vec<PathBuf> {
    let s = store();
    let mut v: Vec<PathBuf> =
        s.local.iter().chain(s.known.iter()).filter(|(_, t)| op.concerns(t)).map(|(p, _)| p.clone()).collect();
    v.sort();
    v.dedup();
    v
}

/// Dossiers techniques qu'on ne parcourt pas
const SKIP: &[&str] = &["node_modules", "target", "__pycache__", "venv"];

/// Recherche complète (dans un fil) : l'index, puis tout ce que contiennent `roots`,
/// sans suivre les liens symboliques. `seen` compte les éléments parcourus.
/// Les fichiers trouvés entrent dans l'index au passage.
pub fn scan(roots: &[PathBuf], op: &TagOp, cancel: &AtomicBool, seen: &AtomicUsize) -> Vec<PathBuf> {
    let mut found = indexed(op);
    let mut stack: Vec<PathBuf> = roots.to_vec();
    for r in roots {
        if op.concerns(&read(r)) {
            found.push(r.clone());
        }
    }
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        let mut reader = DirReader::default();
        for e in rd.flatten() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            let path = e.path();
            seen.fetch_add(1, Ordering::Relaxed);
            if op.concerns(&reader.read(&path)) {
                found.push(path.clone());
            }
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir && !SKIP.contains(&name.as_ref()) {
                stack.push(path);
            }
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Résultat d'une opération : éléments changés avec leurs étiquettes d'avant
/// (pour Ctrl+Z), erreurs, interruption
#[derive(Debug, Default)]
pub struct Applied {
    pub items: Vec<(PathBuf, Vec<String>)>,
    pub errors: Vec<String>,
    pub cancelled: bool,
    /// Import : éléments introuvables sur cet ordinateur
    pub missing: usize,
}

/// Applique l'opération aux éléments (dans un fil). `done` compte l'avancement.
pub fn apply(op: &TagOp, paths: &[PathBuf], cancel: &AtomicBool, done: &AtomicUsize) -> Applied {
    let mut r = Applied::default();
    for p in paths {
        if cancel.load(Ordering::Relaxed) {
            r.cancelled = true;
            break;
        }
        let before = read(p);
        if op.concerns(&before) {
            match write(p, &op.apply_to(&before)) {
                Ok(()) => r.items.push((p.clone(), before)),
                Err(e) => r.errors.push(format!("{} : {e}", p.display())),
            }
        }
        done.fetch_add(1, Ordering::Relaxed);
    }
    r
}

// ---------------------------------------------------------------------------
// Export et import
// ---------------------------------------------------------------------------

/// Première ligne d'un fichier d'export : sert à le reconnaître
const EXPORT_HEADER: &str = "# Arbora : export des étiquettes, version 1";

/// Début du nom proposé pour un fichier d'export
pub const EXPORT_PREFIX: &str = "arbora-etiquettes";

/// Un fichier d'export lu
#[derive(Debug, Default, PartialEq)]
pub struct Export {
    pub defs: Vec<TagDef>,
    pub hidden: Vec<String>,
    pub items: Vec<(PathBuf, Vec<String>)>,
}

/// Chemin écrit dans l'export : « ~/… » sous le dossier personnel, pour retrouver les
/// fichiers sur un autre ordinateur où le nom d'utilisateur diffère
fn portable(p: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| p.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.to_string_lossy()),
        None => p.to_string_lossy().into_owned(),
    }
}

fn local_path(s: &str, home: Option<&Path>) -> PathBuf {
    match (s.strip_prefix("~/"), home) {
        (Some(rest), Some(h)) => h.join(rest),
        _ => PathBuf::from(s),
    }
}

/// Texte de l'export : étiquettes et couleurs, masquées, puis chaque élément connu
/// avec ses étiquettes relues sur le disque (ou dans l'index local).
/// Renvoie le texte et le nombre d'éléments.
pub fn export_text(home: Option<&Path>) -> (String, usize) {
    let (defs, hidden, mut paths) = {
        let s = store();
        let paths: Vec<PathBuf> = s.local.keys().chain(s.known.keys()).cloned().collect();
        (s.defs.clone(), s.hidden.clone(), paths)
    };
    paths.sort();
    paths.dedup();
    let mut out = format!("{EXPORT_HEADER}\n# D nom couleur, H masquée, T chemin étiquettes. « ~ » = dossier personnel.\n");
    for d in &defs {
        out.push_str(&format!("D\t{}\t{}\n", d.name, d.color));
    }
    for h in &hidden {
        out.push_str(&format!("H\t{h}\n"));
    }
    let mut n = 0;
    for p in &paths {
        let tags = read(p);
        let ps = portable(p, home);
        if tags.is_empty() || ps.contains(['\t', '\n', '\r']) {
            continue;
        }
        out.push_str(&format!("T\t{ps}\t{}\n", format_attr(&tags)));
        n += 1;
    }
    (out, n)
}

/// Lit un fichier d'export ; `None` si ce n'en est pas un
pub fn parse_export(text: &str, home: Option<&Path>) -> Option<Export> {
    let mut lines = text.lines();
    if lines.next()?.trim() != EXPORT_HEADER {
        return None;
    }
    let mut e = Export::default();
    for line in lines {
        let mut f = line.splitn(3, '\t');
        match (f.next(), f.next(), f.next()) {
            (Some("D"), Some(name), c) => {
                if let Some(name) = clean_name(name) {
                    let color = c.and_then(|c| c.trim().parse::<u8>().ok()).unwrap_or(0).min(COLORS - 1);
                    e.defs.push(TagDef { name, color });
                }
            }
            (Some("H"), Some(name), _) => {
                if let Some(name) = clean_name(name) {
                    e.hidden.push(name);
                }
            }
            (Some("T"), Some(p), Some(t)) if !p.is_empty() => {
                let tags = parse_attr(t.as_bytes());
                if !tags.is_empty() {
                    e.items.push((local_path(p, home), tags));
                }
            }
            _ => {}
        }
    }
    Some(e)
}

/// Importe (dans un fil) : les étiquettes s'ajoutent à celles déjà posées, rien n'est
/// retiré. Les couleurs ne s'appliquent qu'aux étiquettes nouvelles. Les éléments
/// absents de cet ordinateur sont comptés dans `missing`.
pub fn import(e: &Export, cancel: &AtomicBool, done: &AtomicUsize) -> Applied {
    {
        let mut s = store();
        for d in &e.defs {
            if !s.defs.iter().any(|x| same(&x.name, &d.name)) {
                s.defs.push(d.clone());
            }
        }
        for h in &e.hidden {
            if !s.hidden.iter().any(|x| same(x, h)) {
                s.hidden.push(h.clone());
            }
        }
        s.save();
    }
    let mut r = Applied::default();
    for (p, tags) in &e.items {
        if cancel.load(Ordering::Relaxed) {
            r.cancelled = true;
            break;
        }
        done.fetch_add(1, Ordering::Relaxed);
        let in_index = store().local.contains_key(p);
        if fs::symlink_metadata(p).is_err() && !in_index {
            r.missing += 1;
            continue;
        }
        let before = read(p);
        let mut next = before.clone();
        for t in tags {
            if !next.iter().any(|x| same(x, t)) {
                next.push(t.clone());
            }
        }
        if next != before {
            match write(p, &next) {
                Ok(()) => r.items.push((p.clone(), before)),
                Err(err) => r.errors.push(format!("{} : {err}", p.display())),
            }
        }
    }
    r
}

/// Liste des étiquettes, couleurs et masquées : copie gardée pour Ctrl+Z
pub type Snapshot = (Vec<TagDef>, Vec<String>);

pub fn snapshot() -> Snapshot {
    let s = store();
    (s.defs.clone(), s.hidden.clone())
}

/// Fin de l'opération : la liste des étiquettes suit (renommée, fusionnée, retirée)
pub fn finish(op: &TagOp) {
    let mut s = store();
    match op {
        TagOp::Delete(n) => {
            s.defs.retain(|d| !same(&d.name, n));
            s.hidden.retain(|h| !same(h, n));
        }
        TagOp::Rename(..) => {
            let old = std::mem::take(&mut s.defs);
            for d in old {
                let name = op.map_one(&d.name).unwrap_or(d.name.clone());
                // Fusion : l'étiquette qui existait déjà garde sa couleur
                if let Some(x) = s.defs.iter_mut().find(|x| same(&x.name, &name)) {
                    if same(&d.name, &name) {
                        x.color = d.color;
                    }
                } else {
                    s.defs.push(TagDef { name, color: d.color });
                }
            }
            let hidden = std::mem::take(&mut s.hidden);
            s.hidden = hidden.iter().filter_map(|h| op.map_one(h)).collect();
        }
    }
    s.save();
}

/// Annulation (Ctrl+Z) : étiquettes d'avant remises sur chaque élément,
/// liste des étiquettes remise telle qu'elle était
#[derive(Clone, Debug)]
pub struct TagUndo {
    pub items: Vec<(PathBuf, Vec<String>)>,
    pub before: Snapshot,
}

pub fn undo(u: &TagUndo) -> Vec<String> {
    let mut errors = Vec::new();
    for (p, tags) in &u.items {
        if let Err(e) = write(p, tags) {
            errors.push(format!("{} : {e}", p.display()));
        }
    }
    let mut s = store();
    s.defs = u.before.0.clone();
    s.hidden = u.before.1.clone();
    s.save();
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn format() {
        assert_eq!(parse_attr(b"Examens, cours ,,examens,Cours/1re  annee"), v(&["Examens", "cours", "Cours/1re annee"]));
        assert_eq!(format_attr(&v(&["a", "b c"])), "a,b c");
        assert_eq!(clean_name("  a,b\n "), Some("a b".into()));
        assert_eq!(clean_name(" / École / 1re /"), Some("École/1re".into()));
        assert_eq!(clean_name(" , "), None);
        assert!(matches("Cours/1re", "cours"));
        assert!(matches("ÉCOLE", "école"));
        assert!(!matches("Coursier", "Cours"));
        assert_eq!(tag_of_path(&tag_path("Examens")), Some("Examens".into()));
        assert_eq!(tag_of_path(Path::new("/home/x")), None);
    }

    #[test]
    fn index() {
        let mut s = Store::default();
        s.parse("# x\nD\tExamens\t6\nD\tBrouillon\t99\nL\t/clé/a.pdf\tExamens,Cours/1re\nK\t/doc/b.txt\tcours\nL\t\tvide\n");
        assert_eq!(s.defs, vec![TagDef { name: "Examens".into(), color: 6 }, TagDef { name: "Brouillon".into(), color: COLORS - 1 }]);
        assert_eq!(s.find("examens"), vec![PathBuf::from("/clé/a.pdf")]);
        assert_eq!(s.find("Cours"), vec![PathBuf::from("/clé/a.pdf"), PathBuf::from("/doc/b.txt")]);
        let mut t = Store::default();
        t.parse(&s.serialize());
        assert_eq!(t.local, s.local);
        assert_eq!(t.known, s.known);
        assert_eq!(t.defs, s.defs);
        assert!(s.moved(Path::new("/clé"), Path::new("/usb")));
        assert_eq!(s.find("examens"), vec![PathBuf::from("/usb/a.pdf")]);
        // Fichier vu sans étiquette : oublié
        s.note_known(Path::new("/doc/b.txt"), &[]);
        assert!(s.known.is_empty());
        s.note_known(Path::new("/doc/c.txt"), &v(&["Nouveau"]));
        assert!(s.defs.iter().any(|d| d.name == "Nouveau" && d.color == 0));
    }

    /// Écriture réelle : attribut étendu si le dossier temporaire l'accepte,
    /// sinon index local. Dans les deux cas, on relit la même chose.
    #[test]
    fn disque() {
        let dir = std::env::temp_dir().join(format!("arbora-tags-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("note.txt");
        fs::write(&f, "x").unwrap();
        write(&f, &v(&["Examens", "Cours/1re"])).unwrap();
        assert_eq!(read(&f), v(&["Examens", "Cours/1re"]));
        assert!(find("cours").contains(&f));
        let g = dir.join("copie.txt");
        fs::write(&g, "x").unwrap();
        copy(&f, &g);
        assert_eq!(read(&g), v(&["Examens", "Cours/1re"]));
        write(&f, &[]).unwrap();
        assert!(read(&f).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn regles() {
        let r = parse_rules(
            "# x\n[Type/Facture]\ncouleur = Aucune\nmots = facture, IBAN , \ndossiers = Factures\n\n[Statut/À traiter]\ncouleur = rouge\n[ ]\ninconnu = 1\n",
        );
        assert_eq!(r.len(), 2);
        assert_eq!(r[0], Rule { name: "Type/Facture".into(), color: Some(0), words: v(&["facture", "IBAN"]), folders: v(&["Factures"]) });
        assert_eq!(r[1].color, Some(6));
        assert_eq!(color_from_name("Grün"), Some(2));
        assert_eq!(color_from_name("fuchsia"), None);
        assert_eq!(color_from_name("Vert foncé"), Some(11));
        assert_eq!(color_from_name("Anthracite"), Some(15));
        let mut s = Store::default();
        s.defaults_done = true;
        let mut t = Store::default();
        t.parse(&s.serialize());
        assert!(t.defaults_done);
    }

    #[test]
    fn groupes() {
        let d = |n: &str, c: u8| TagDef { name: n.into(), color: c };
        let defs = vec![
            d("Type/Facture", 0),
            d("Divers", 0),
            d("Statut/Fait", 2),
            d("Organisme/CPJU", 0),
            d("Statut/À traiter", 6),
            d("Statut/Perso", 3),
        ];
        let order = ["Statut/À traiter", "Statut/En attente", "Statut/Fait"];
        let g = sidebar_groups(&defs, &order, &["type".to_string()]);
        let facets: Vec<&str> = g.iter().map(|g| g.facet.as_str()).collect();
        assert_eq!(facets, vec!["Statut", "Organisme", "Type", ""]);
        let st: Vec<&str> = g[0].tags.iter().map(|t| t.1.as_str()).collect();
        assert_eq!(st, vec!["À traiter", "Fait", "Perso"]);
        assert!(g[2].collapsed && !g[0].collapsed);
        assert_eq!(g[3].tags[0].1, "Divers");
        assert_eq!(facet_of("Cours/1re/a"), "Cours");
    }

    #[test]
    fn suggestions() {
        let rules = parse_rules(
            "[Statut/À traiter]\ndossiers = A traiter\n[Type/Facture]\nmots = facture, IBAN\n[Type/Correspondance]\nmots = lettre\n[Organisme/SER]\nmots = SER\n[Type/PV]\nmots = PV, séance\n",
        );
        let p = Path::new("/doc/00. A traiter/2025-03 Facture_Swisscom.pdf");
        let s = suggest(p, Some("Lettre avec IBAN CH12 et montant"), &rules, &[], &[]);
        let names: Vec<(&str, bool)> = s.iter().map(|x| (x.tag.as_str(), x.checked)).collect();
        // Facture : nom (2) + texte (1) ; Correspondance : texte (1), non cochée (Type exclusif)
        assert_eq!(names, vec![("Statut/À traiter", true), ("Type/Facture", true), ("Type/Correspondance", false)]);
        assert_eq!(s[0].why, Why::Folder("A traiter".into()));
        // Sigle : « ser » dans une phrase ne compte pas, « SER » oui
        let t = suggest(Path::new("/x/note.txt"), Some("il faut le ser rer"), &rules, &[], &[]);
        assert!(t.is_empty());
        let t = suggest(Path::new("/x/note.txt"), Some("Comité SER, séance du 3"), &rules, &[], &[]);
        assert!(t.iter().any(|x| x.tag == "Organisme/SER") && t.iter().any(|x| x.tag == "Type/PV"));
        // Déjà posée ou masquée : pas reproposée
        let t = suggest(p, None, &rules, &v(&["statut/à traiter"]), &v(&["Type/Facture"]));
        assert!(t.is_empty());
        assert_eq!(strip_numbering("01.02. Impots"), "Impots");
        assert_eq!(strip_numbering("05-Raiffeisen"), "Raiffeisen");
        assert_eq!(strip_numbering("2024"), "2024");
        assert!(has_word("montant du", "montant du") && !has_word("facturation", "facture"));
    }

    #[test]
    fn export_import() {
        let home = Path::new("/home/moi");
        assert_eq!(portable(Path::new("/home/moi/Docs/a.pdf"), Some(home)), "~/Docs/a.pdf");
        assert_eq!(local_path("~/Docs/a.pdf", Some(Path::new("/home/autre"))), PathBuf::from("/home/autre/Docs/a.pdf"));
        let text = format!("{EXPORT_HEADER}\n# x\nD\tType/Facture\t0\nD\tStatut/Fait\t2\nH\tVieux\nT\t~/Docs/a.pdf\tType/Facture,Statut/Fait\nT\t/mnt/b.txt\tX\n");
        let e = parse_export(&text, Some(home)).unwrap();
        assert_eq!(e.defs.len(), 2);
        assert_eq!(e.hidden, v(&["Vieux"]));
        assert_eq!(e.items[0], (PathBuf::from("/home/moi/Docs/a.pdf"), v(&["Type/Facture", "Statut/Fait"])));
        assert_eq!(e.items[1].0, PathBuf::from("/mnt/b.txt"));
        assert!(parse_export("autre chose", None).is_none());
        // Import réel : un fichier présent reçoit les étiquettes en plus des siennes,
        // un fichier absent est compté
        let dir = std::env::temp_dir().join(format!("arbora-tags-imp-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("c.txt");
        fs::write(&f, "x").unwrap();
        write(&f, &v(&["ZzDeja"])).unwrap();
        let e = Export {
            defs: vec![TagDef { name: "ZzImporte".into(), color: 5 }],
            hidden: vec![],
            items: vec![(f.clone(), v(&["ZzImporte", "zzdeja"])), (dir.join("absent.txt"), v(&["ZzImporte"]))],
        };
        let (cancel, done) = (AtomicBool::new(false), AtomicUsize::new(0));
        let r = import(&e, &cancel, &done);
        assert_eq!(r.missing, 1);
        assert_eq!(r.items.len(), 1);
        assert_eq!(read(&f), v(&["ZzDeja", "ZzImporte"]));
        assert_eq!(color_of("ZzImporte"), 5);
        // L'export contient le fichier
        let (t, n) = export_text(None);
        assert!(n >= 1 && t.contains("ZzImporte") && t.starts_with(EXPORT_HEADER));
        let _ = fs::remove_dir_all(&dir);
    }

    /// Étiquetage récursif : contenu et sous-dossiers, autres étiquettes gardées.
    /// Les tests tournent en parallèle sur le même index : chaque test a ses propres
    /// noms d'étiquettes.
    #[test]
    fn recursif() {
        let dir = std::env::temp_dir().join(format!("arbora-tags-rec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sous/plus")).unwrap();
        fs::create_dir_all(dir.join(".cache")).unwrap();
        for f in ["a.txt", "sous/b.txt", "sous/plus/c.txt", ".cache/x"] {
            fs::write(dir.join(f), "x").unwrap();
        }
        let (c, d) = (AtomicBool::new(false), AtomicUsize::new(0));
        let items = items_under(&[dir.clone()], true, 1000, &c);
        assert_eq!(items.len(), 6); // dossier, a, sous, b, plus, c (pas .cache)
        assert_eq!(items_under(&[dir.clone()], false, 1000, &c), vec![dir.clone()]);
        let b = dir.join("sous/b.txt");
        write(&b, &v(&["ZzRecGarde", "ZzRecVieux"])).unwrap();
        let r = edit_many(&items, &v(&["ZzRec"]), &v(&["zzrecvieux"]), &c, &d);
        assert_eq!(r.items.len(), 6);
        assert_eq!(read(&b), v(&["ZzRecGarde", "ZzRec"]));
        assert_eq!(read(&dir.join("sous/plus/c.txt")), v(&["ZzRec"]));
        assert!(read(&dir.join(".cache/x")).is_empty());
        let errs = undo(&TagUndo { items: r.items, before: snapshot() });
        assert!(errs.is_empty());
        assert_eq!(read(&b), v(&["ZzRecGarde", "ZzRecVieux"]));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn operations() {
        let r = TagOp::Rename("Cours".into(), "École".into());
        assert!(r.concerns(&v(&["cours/1re"])));
        assert_eq!(r.apply_to(&v(&["Cours", "cours/1re", "Examens"])), v(&["École", "École/1re", "Examens"]));
        // Fusion : pas de doublon
        let f = TagOp::Rename("Factures".into(), "Type/Facture".into());
        assert_eq!(f.apply_to(&v(&["Factures", "Type/Facture"])), v(&["Type/Facture"]));
        let d = TagOp::Delete("Cours".into());
        assert!(!d.concerns(&v(&["Cours/1re"])));
        assert_eq!(d.apply_to(&v(&["cours", "Cours/1re"])), v(&["Cours/1re"]));
    }

    /// Fusion, Ctrl+Z, recherche dans un dossier : sur le vrai disque
    #[test]
    fn fusion_et_annulation() {
        let dir = std::env::temp_dir().join(format!("arbora-tags-op-{}", std::process::id()));
        fs::create_dir_all(dir.join("sous")).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("sous/b.txt"));
        fs::write(&a, "x").unwrap();
        fs::write(&b, "x").unwrap();
        write(&a, &v(&["ZzVieux", "ZzGarde"])).unwrap();
        write(&b, &v(&["ZzVieux/sous"])).unwrap();
        set_color("ZzNeuf", 4);
        set_color("ZzVieux", 6);
        let op = TagOp::Rename("ZzVieux".into(), "ZzNeuf".into());
        let (cancel, seen) = (AtomicBool::new(false), AtomicUsize::new(0));
        let found = scan(&[dir.clone()], &op, &cancel, &seen);
        assert!(found.contains(&a) && found.contains(&b));
        let before = snapshot();
        let done = AtomicUsize::new(0);
        let r = apply(&op, &found, &cancel, &done);
        assert!(r.errors.is_empty());
        finish(&op);
        assert_eq!(read(&a), v(&["ZzNeuf", "ZzGarde"]));
        assert_eq!(read(&b), v(&["ZzNeuf/sous"]));
        // La couleur de l'étiquette existante est gardée
        assert_eq!(color_of("ZzNeuf"), 4);
        assert!(!defs().iter().any(|d| d.name == "ZzVieux"));
        let errs = undo(&TagUndo { items: r.items, before });
        assert!(errs.is_empty());
        assert_eq!(read(&a), v(&["ZzVieux", "ZzGarde"]));
        assert_eq!(color_of("ZzVieux"), 6);
        set_hidden("ZzGarde", true);
        assert!(is_hidden("zzgarde") && !visible_defs().iter().any(|d| d.name == "ZzGarde"));
        let _ = fs::remove_dir_all(&dir);
    }
}
