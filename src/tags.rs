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

/// Couleurs dans l'ordre du Finder : 0 aucune, 1 gris, 2 vert, 3 violet, 4 bleu,
/// 5 jaune, 6 rouge, 7 orange
pub const COLORS: u8 = 8;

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
#[allow(dead_code)]
pub fn rules() -> Vec<Rule> {
    store().rules.clone()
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
        assert_eq!(s.defs, vec![TagDef { name: "Examens".into(), color: 6 }, TagDef { name: "Brouillon".into(), color: 7 }]);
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
