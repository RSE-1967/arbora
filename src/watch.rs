//! Surveillance du dossier affiché : quand un fichier y est créé, supprimé ou renommé
//! par une autre application, la vue se met à jour seule.
//!
//! Le système met à jour la date de modification d'un dossier à chaque ajout, retrait
//! ou renommage d'un élément. Un fil vérifie cette date (un seul appel système) toutes
//! les 700 ms, ou toutes les 2 s pour un partage réseau. Ce procédé marche partout :
//! Linux, Windows, macOS et partages réseau, sans dépendance supplémentaire.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

pub struct DirWatch {
    target: Arc<Mutex<Option<PathBuf>>>,
    rx: Receiver<(PathBuf, Option<SystemTime>)>,
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl DirWatch {
    /// `notify` est appelé à chaque changement (pour redessiner la fenêtre)
    pub fn spawn(notify: impl Fn() + Send + 'static, remote: impl Fn(&Path) -> bool + Send + 'static) -> Self {
        let target: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
        let (tx, rx) = mpsc::channel();
        let t = target.clone();
        std::thread::spawn(move || {
            let mut watched: Option<(PathBuf, Option<SystemTime>)> = None;
            loop {
                let wanted = t.lock().ok().and_then(|g| g.clone());
                let slow = wanted.as_deref().map_or(false, |p| remote(p));
                match (&mut watched, wanted) {
                    (Some((p, last)), Some(w)) if *p == w => {
                        let now = mtime(p);
                        if now != *last {
                            *last = now;
                            if tx.send((p.clone(), now)).is_err() {
                                return;
                            }
                            notify();
                        }
                    }
                    (_, Some(w)) => {
                        let m = mtime(&w);
                        watched = Some((w, m));
                    }
                    (_, None) => watched = None,
                }
                std::thread::sleep(Duration::from_millis(if slow { 2000 } else { 700 }));
            }
        });
        DirWatch { target, rx }
    }

    /// Dossier à surveiller (None : aucun, par exemple dans Récents)
    pub fn set(&self, p: Option<PathBuf>) {
        if let Ok(mut g) = self.target.lock() {
            if *g != p {
                *g = p;
            }
        }
    }

    /// Dossier modifié depuis le dernier appel, avec sa nouvelle date
    pub fn changed(&self) -> Option<(PathBuf, Option<SystemTime>)> {
        let mut last = None;
        while let Ok(p) = self.rx.try_recv() {
            last = Some(p);
        }
        last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detecte_un_nouveau_fichier() {
        let d = std::env::temp_dir().join(format!("fichiers-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let w = DirWatch::spawn(|| {}, |_| false);
        w.set(Some(d.clone()));
        std::thread::sleep(Duration::from_millis(900));
        assert_eq!(w.changed(), None);
        // Certains systèmes de fichiers n'ont qu'une précision d'une seconde
        std::thread::sleep(Duration::from_millis(1100));
        std::fs::write(d.join("nouveau.txt"), b"x").unwrap();
        std::thread::sleep(Duration::from_millis(1600));
        assert_eq!(w.changed().map(|c| c.0), Some(d.clone()));
        let _ = std::fs::remove_dir_all(&d);
    }
}
