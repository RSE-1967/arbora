//! Copies et déplacements en arrière-plan, avec progression, et annulation (Ctrl+Z).
//! La fenêtre reste utilisable pendant qu'une grosse copie se fait.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Copy,
    Move,
}

/// Résultat d'une opération : paires (source, destination) réussies et erreurs
#[derive(Debug, Default)]
pub struct OpResult {
    pub done: Vec<(PathBuf, PathBuf)>,
    pub errors: Vec<String>,
    pub cancelled: bool,
}

/// Opération en cours, suivie par l'interface
pub struct Running {
    pub kind: OpKind,
    pub label: String,
    /// Taille totale, calculée par le fil de copie (0 tant qu'elle n'est pas connue)
    pub total: Arc<AtomicU64>,
    pub progress: Arc<AtomicU64>,
    pub cancel: Arc<AtomicBool>,
    pub rx: Receiver<OpResult>,
}

impl Running {
    pub fn fraction(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return 0.0;
        }
        (self.progress.load(Ordering::Relaxed) as f64 / total as f64).min(1.0) as f32
    }
}

/// Taille totale à traiter (fichiers, récursivement)
pub fn total_size(paths: &[PathBuf]) -> u64 {
    paths
        .iter()
        .map(|p| match fs::symlink_metadata(p) {
            Ok(m) if m.is_dir() => crate::fs_ops::dir_stats(p).2,
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Copie récursive qui compte les octets copiés et peut être interrompue
pub fn copy_progress(src: &Path, dst: &Path, progress: &AtomicU64, cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, t!("annulé")));
    }
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(src)?;
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, dst);
        #[cfg(not(unix))]
        {
            let _ = target;
            return fs::copy(src, dst).map(|_| ());
        }
    }
    if meta.is_dir() {
        fs::create_dir_all(dst)?;
        // Les étiquettes suivent la copie (fs::copy ne recopie pas les attributs)
        crate::tags::copy(src, dst);
        for e in fs::read_dir(src)? {
            let e = e?;
            copy_progress(&e.path(), &dst.join(e.file_name()), progress, cancel)?;
        }
        return Ok(());
    }
    let mut input = fs::File::open(src)?;
    let mut output = fs::File::create(dst)?;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(output);
            let _ = fs::remove_file(dst);
            return Err(io::Error::new(io::ErrorKind::Interrupted, t!("annulé")));
        }
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n])?;
        progress.fetch_add(n as u64, Ordering::Relaxed);
    }
    output.set_permissions(meta.permissions())?;
    if let Ok(t) = meta.modified() {
        let _ = output.set_modified(t);
    }
    drop(output);
    crate::tags::copy(src, dst);
    Ok(())
}

fn remove_all(p: &Path) -> io::Result<()> {
    if fs::symlink_metadata(p)?.is_dir() {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

/// Exécute l'opération (dans le fil appelant). Les destinations de `replace`
/// (choix « Remplacer ») partent d'abord à la corbeille, ou sont supprimées si la
/// corbeille n'est pas disponible à cet endroit.
pub fn run(kind: OpKind, items: &[(PathBuf, PathBuf)], replace: &[PathBuf], progress: &AtomicU64, cancel: &AtomicBool) -> OpResult {
    let mut r = OpResult::default();
    for (src, dst) in items {
        if cancel.load(Ordering::Relaxed) {
            r.cancelled = true;
            break;
        }
        if src.is_dir() && dst.starts_with(src) {
            r.errors.push(tf!("« {} » ne peut pas aller dans lui-même", crate::fs_ops::name_of(src)));
            continue;
        }
        if replace.contains(dst) && fs::symlink_metadata(dst).is_ok() {
            // Les tests ne remplissent pas la vraie corbeille
            #[cfg(not(test))]
            let gone = crate::fs_ops::move_to_trash(dst).map(|_| ()).or_else(|_| remove_all(dst));
            #[cfg(test)]
            let gone = remove_all(dst);
            if let Err(e) = gone {
                r.errors.push(tf!("Impossible de remplacer « {} » : {}", crate::fs_ops::name_of(dst), e));
                continue;
            }
        }
        let res = match kind {
            OpKind::Copy => copy_progress(src, dst, progress, cancel),
            OpKind::Move => match fs::rename(src, dst) {
                // Même disque : instantané
                Ok(()) => Ok(()),
                // Autre disque : copie puis suppression de l'original
                Err(_) => copy_progress(src, dst, progress, cancel).and_then(|_| remove_all(src)),
            },
        };
        match res {
            Ok(()) => r.done.push((src.clone(), dst.clone())),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                let _ = remove_all(dst);
                r.cancelled = true;
                break;
            }
            Err(e) => r.errors.push(format!("{} : {e}", crate::fs_ops::name_of(src))),
        }
    }
    r
}

/// Lance l'opération dans un fil séparé. `notify` est appelé à la fin (rafraîchir l'écran).
/// `replace` : destinations existantes à remplacer (voir `run`).
pub fn start(kind: OpKind, items: Vec<(PathBuf, PathBuf)>, replace: Vec<PathBuf>, notify: impl Fn() + Send + 'static) -> Running {
    let label = match (kind, items.len()) {
        (OpKind::Copy, 1) => tf!("Copie de « {} »", crate::fs_ops::name_of(&items[0].0)),
        (OpKind::Move, 1) => tf!("Déplacement de « {} »", crate::fs_ops::name_of(&items[0].0)),
        (OpKind::Copy, n) => tf!("Copie de {} éléments", n),
        (OpKind::Move, n) => tf!("Déplacement de {} éléments", n),
    };
    let progress = Arc::new(AtomicU64::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let total = Arc::new(AtomicU64::new(0));
    let (p, c, t) = (progress.clone(), cancel.clone(), total.clone());
    std::thread::spawn(move || {
        // Parcours du dossier hors de l'interface : il peut être long. Inutile pour un
        // déplacement, presque toujours instantané (simple renommage sur le même disque).
        if kind == OpKind::Copy {
            let sources: Vec<PathBuf> = items.iter().map(|(s, _)| s.clone()).collect();
            t.store(total_size(&sources).max(1), Ordering::Relaxed);
        }
        let r = run(kind, &items, &replace, &p, &c);
        let _ = tx.send(r);
        notify();
    });
    Running { kind, label, total, progress, cancel, rx }
}

/// Conflits de noms : chaque source avec sa destination dans `dir`, ou `None` si un
/// élément du même nom y existe déjà (à demander : remplacer, garder les deux…).
/// Copier un élément dans son propre dossier n'est pas un conflit : la copie prend
/// directement le nom « nom (2) ».
pub fn plan_conflicts(sources: &[PathBuf], dir: &Path) -> Vec<(PathBuf, Option<PathBuf>)> {
    let mut taken: Vec<PathBuf> = Vec::new();
    let mut v = Vec::new();
    for s in sources {
        let name = crate::fs_ops::name_of(s);
        let d = dir.join(&name);
        let exists = fs::symlink_metadata(&d).is_ok();
        let dst = if exists && d == *s {
            Some(free_path(dir, &name, &taken))
        } else if exists || taken.contains(&d) {
            None
        } else {
            Some(d)
        };
        if let Some(d) = &dst {
            taken.push(d.clone());
        }
        v.push((s.clone(), dst));
    }
    v
}

/// Chemin libre dans `dir` (« nom (2).ext »…), en évitant aussi `taken`
pub fn free_path(dir: &Path, name: &str, taken: &[PathBuf]) -> PathBuf {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let mut d = dir.join(name);
    let mut n = 2;
    while fs::symlink_metadata(&d).is_ok() || taken.contains(&d) {
        d = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    d
}

/// Destinations libres dans `dir` pour chaque source (« nom (2).ext » si besoin)
#[allow(dead_code)]
pub fn plan(sources: &[PathBuf], dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut taken: Vec<PathBuf> = Vec::new();
    sources
        .iter()
        .map(|s| {
            let name = crate::fs_ops::name_of(s);
            let mut d = crate::fs_ops::unique_path(dir, &name);
            // Deux sources du même nom : on évite aussi les destinations déjà prévues
            let mut n = 2;
            while taken.contains(&d) {
                let (stem, ext) = match name.rfind('.') {
                    Some(i) if i > 0 => (&name[..i], &name[i..]),
                    _ => (name.as_str(), ""),
                };
                d = dir.join(format!("{stem} ({n}){ext}"));
                n += 1;
            }
            taken.push(d.clone());
            (s.clone(), d)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Annulation
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum Undo {
    Rename(PathBuf, PathBuf),
    Moved(Vec<(PathBuf, PathBuf)>),
    Copied(Vec<PathBuf>),
    /// Éléments dans la corbeille (leur chemin dans la corbeille)
    Trashed(Vec<PathBuf>),
    Created(PathBuf),
    /// Étiquette renommée, fusionnée ou supprimée sur plusieurs éléments
    Tags(crate::tags::TagUndo),
}

impl Undo {
    pub fn describe(&self) -> String {
        match self {
            Undo::Rename(..) => "renommage".into(),
            Undo::Moved(v) => tf!("déplacement de {} élément(s)", v.len()),
            Undo::Copied(v) => tf!("copie de {} élément(s)", v.len()),
            Undo::Trashed(v) => tf!("mise à la corbeille de {} élément(s)", v.len()),
            Undo::Created(_) => t!("création").into(),
            Undo::Tags(u) => tf!("étiquettes de {} élément(s)", u.items.len()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fichiers-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn copie_et_deplacement() {
        let d = tmp("ops");
        let src = d.join("src");
        fs::create_dir_all(src.join("sous")).unwrap();
        fs::write(src.join("a.txt"), vec![7u8; 3_000_000]).unwrap();
        fs::write(src.join("sous/b.txt"), b"bonjour").unwrap();
        let dest = d.join("dest");
        fs::create_dir_all(&dest).unwrap();

        let items = plan(&[src.clone()], &dest);
        assert_eq!(items[0].1, dest.join("src"));
        let p = AtomicU64::new(0);
        let c = AtomicBool::new(false);
        let r = run(OpKind::Copy, &items, &[], &p, &c);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(p.load(Ordering::Relaxed), 3_000_007);
        assert_eq!(fs::read(dest.join("src/sous/b.txt")).unwrap(), b"bonjour");

        // Deuxième copie : « src (2) »
        let items = plan(&[src.clone()], &dest);
        assert_eq!(items[0].1, dest.join("src (2)"));

        // Déplacement sur le même disque
        let items = plan(&[src.join("a.txt")], &dest);
        let r = run(OpKind::Move, &items, &[], &AtomicU64::new(0), &c);
        assert_eq!(r.done.len(), 1);
        assert!(!src.join("a.txt").exists() && dest.join("a.txt").exists());

        // Un dossier ne va pas dans lui-même
        let r = run(OpKind::Move, &[(src.clone(), src.join("sous/src"))], &[], &AtomicU64::new(0), &c);
        assert_eq!(r.errors.len(), 1);

        // Interruption
        let stop = AtomicBool::new(true);
        let r = run(OpKind::Copy, &plan(&[dest.join("a.txt")], &d), &[], &AtomicU64::new(0), &stop);
        assert!(r.cancelled);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn plan_noms_en_double() {
        let d = tmp("plan");
        let v = plan(&[PathBuf::from("/x/a.txt"), PathBuf::from("/y/a.txt")], &d);
        assert_eq!(v[0].1, d.join("a.txt"));
        assert_eq!(v[1].1, d.join("a (2).txt"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn conflits_remplacer_fusionner() {
        let d = tmp("conflits");
        let (a, b) = (d.join("a"), d.join("b"));
        fs::create_dir_all(a.join("doss")).unwrap();
        fs::create_dir_all(b.join("doss")).unwrap();
        fs::write(a.join("f.txt"), b"nouveau").unwrap();
        fs::write(b.join("f.txt"), b"ancien").unwrap();
        fs::write(a.join("doss/x.txt"), b"x").unwrap();
        fs::write(b.join("doss/y.txt"), b"y").unwrap();
        fs::write(a.join("libre.txt"), b"l").unwrap();

        // Conflits détectés, élément libre prévu tel quel
        let v = plan_conflicts(&[a.join("f.txt"), a.join("doss"), a.join("libre.txt")], &b);
        assert_eq!(v[0].1, None);
        assert_eq!(v[1].1, None);
        assert_eq!(v[2].1, Some(b.join("libre.txt")));
        // Copie dans son propre dossier : pas de question, « f (2).txt »
        let v = plan_conflicts(&[a.join("f.txt")], &a);
        assert_eq!(v[0].1, Some(a.join("f (2).txt")));
        assert_eq!(free_path(&b, "f.txt", &[b.join("f (2).txt")]), b.join("f (3).txt"));

        // Remplacer un fichier, fusionner un dossier
        let c = AtomicBool::new(false);
        let items = vec![(a.join("f.txt"), b.join("f.txt")), (a.join("doss"), b.join("doss"))];
        let r = run(OpKind::Copy, &items, &[b.join("f.txt")], &AtomicU64::new(0), &c);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(fs::read(b.join("f.txt")).unwrap(), b"nouveau");
        assert!(b.join("doss/x.txt").exists() && b.join("doss/y.txt").exists());

        // Fusion par déplacement : le dossier source disparaît, le contenu est réuni
        fs::write(a.join("doss/z.txt"), b"z").unwrap();
        let r = run(OpKind::Move, &[(a.join("doss"), b.join("doss"))], &[], &AtomicU64::new(0), &c);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert!(!a.join("doss").exists() && b.join("doss/z.txt").exists() && b.join("doss/y.txt").exists());
        let _ = fs::remove_dir_all(&d);
    }
}
