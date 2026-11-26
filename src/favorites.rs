//! Favoris (fichiers et dossiers étoilés).
//! Nautilus garde les siens dans une base privée que ses développeurs demandent de ne pas
//! modifier ; RSE-FS tient donc sa propre liste, un chemin par ligne, dans
//! ~/.local/share/rse-fs/favoris (ou l'équivalent sous Windows et macOS).

use std::fs;
use std::path::{Path, PathBuf};

pub fn file() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join(crate::desktop::APP_DIR).join("favoris"))
}

pub fn parse(text: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let p = PathBuf::from(l);
        if !v.contains(&p) {
            v.push(p);
        }
    }
    v
}

pub fn serialize(list: &[PathBuf]) -> String {
    let mut s = String::from("# Favoris de RSE-FS, un chemin par ligne\n");
    for p in list {
        s.push_str(&p.to_string_lossy());
        s.push('\n');
    }
    s
}

pub fn load() -> Vec<PathBuf> {
    file().and_then(|f| fs::read_to_string(f).ok()).map(|t| parse(&t)).unwrap_or_default()
}

pub fn save(list: &[PathBuf]) -> std::io::Result<()> {
    let f = file().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, t!("dossier de données")))?;
    if let Some(d) = f.parent() {
        fs::create_dir_all(d)?;
    }
    fs::write(f, serialize(list))
}

/// Ajoute ou retire ; renvoie vrai si l'élément est désormais favori.
pub fn toggle(list: &mut Vec<PathBuf>, p: &Path) -> bool {
    if let Some(i) = list.iter().position(|x| x == p) {
        list.remove(i);
        false
    } else {
        list.push(p.to_path_buf());
        true
    }
}

/// Suit un renommage ou un déplacement (y compris le contenu d'un dossier déplacé).
pub fn moved(list: &mut [PathBuf], from: &Path, to: &Path) -> bool {
    let mut changed = false;
    for p in list.iter_mut() {
        if let Ok(rest) = p.strip_prefix(from) {
            *p = if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) };
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favoris() {
        let mut l = parse("# x\n/a/b\n\n/a/b\n/c d/e.pdf\n");
        assert_eq!(l, vec![PathBuf::from("/a/b"), PathBuf::from("/c d/e.pdf")]);
        assert!(!toggle(&mut l, Path::new("/a/b")));
        assert!(toggle(&mut l, Path::new("/z")));
        assert_eq!(parse(&serialize(&l)), l);
        let mut m = vec![PathBuf::from("/doc/x"), PathBuf::from("/doc/x/y.txt"), PathBuf::from("/autre")];
        assert!(moved(&mut m, Path::new("/doc/x"), Path::new("/cours/x2")));
        assert_eq!(m, vec![PathBuf::from("/cours/x2"), PathBuf::from("/cours/x2/y.txt"), PathBuf::from("/autre")]);
    }
}
