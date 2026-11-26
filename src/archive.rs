//! Archives : reconnaissance, extraction et compression.
//!
//! - ZIP : lu et écrit en pur Rust (crate zip), sans outil externe.
//! - tar, tar.gz, tar.xz, tar.bz2, tar.zst : outil `tar` du système (présent sous
//!   Linux, macOS et Windows 10 ou plus récent).
//! - 7z, rar : 7-Zip (`7zz`, `7z`, `7za`) ou `bsdtar`, s'ils sont installés.
//! - .gz, .xz, .bz2, .zst d'un seul fichier : gzip, xz, bzip2, zstd.
//!
//! L'extraction suit Nautilus : le contenu est d'abord extrait dans un dossier
//! temporaire caché. S'il ne contient qu'un seul élément, cet élément est placé à
//! côté de l'archive ; sinon, tout va dans un dossier qui porte le nom de l'archive.
//! On ne mélange ainsi jamais le contenu d'une archive avec les fichiers déjà présents.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Zip,
    /// tar, compressé ou non
    Tar,
    SevenZ,
    Rar,
    /// Un seul fichier compressé (.gz, .xz, .bz2, .zst)
    Single,
}

/// Formats proposés pour compresser
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    TarGz,
    TarXz,
    TarZst,
    SevenZ,
}

impl Format {
    pub const ALL: [Format; 5] = [Format::Zip, Format::TarGz, Format::TarXz, Format::TarZst, Format::SevenZ];

    pub fn ext(self) -> &'static str {
        match self {
            Format::Zip => ".zip",
            Format::TarGz => ".tar.gz",
            Format::TarXz => ".tar.xz",
            Format::TarZst => ".tar.zst",
            Format::SevenZ => ".7z",
        }
    }

    pub fn describe(self) -> &'static str {
        match self {
            Format::Zip => t!("s'ouvre partout, Windows et Mac compris"),
            Format::TarGz => t!("courant sous Linux, rapide"),
            Format::TarXz => t!("plus petit, plus lent"),
            Format::TarZst => t!("petit et très rapide"),
            Format::SevenZ => t!("très petit, demande 7-Zip pour l'ouvrir"),
        }
    }
}

const TAR_EXTS: [&str; 10] = [".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.bz2", ".tbz2", ".tbz", ".tar.zst", ".tzst"];
const SINGLE_EXTS: [&str; 4] = [".gz", ".xz", ".bz2", ".zst"];

/// Type d'archive d'après le nom du fichier
pub fn kind(path: &Path) -> Option<Kind> {
    let n = path.file_name()?.to_string_lossy().to_lowercase();
    if n.ends_with(".zip") {
        Some(Kind::Zip)
    } else if TAR_EXTS.iter().any(|e| n.ends_with(e)) {
        Some(Kind::Tar)
    } else if n.ends_with(".7z") {
        Some(Kind::SevenZ)
    } else if n.ends_with(".rar") {
        Some(Kind::Rar)
    } else if SINGLE_EXTS.iter().any(|e| n.ends_with(e)) {
        Some(Kind::Single)
    } else {
        None
    }
}

/// Nom sans les extensions d'archive : « projet.tar.gz » → « projet »
pub fn base_name(path: &Path) -> String {
    let n = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let low = n.to_lowercase();
    let mut exts: Vec<&str> = TAR_EXTS.iter().chain(SINGLE_EXTS.iter()).copied().collect();
    exts.extend([".zip", ".7z", ".rar"]);
    // Extension la plus longue d'abord (« .tar.gz » avant « .gz »)
    exts.sort_by_key(|e| std::cmp::Reverse(e.len()));
    for e in exts {
        if low.ends_with(e) && n.len() > e.len() {
            return n[..n.len() - e.len()].to_string();
        }
    }
    n
}

/// Programme trouvé dans le PATH (et les dossiers habituels), avec son chemin
pub fn tool(names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|n| crate::apps::find_program(n)).or_else(|| {
        if cfg!(windows) {
            let p = PathBuf::from(r"C:\Program Files\7-Zip\7z.exe");
            names.contains(&"7z").then_some(p).filter(|p| p.exists())
        } else {
            None
        }
    })
}

fn seven_zip() -> Option<PathBuf> {
    tool(&["7zz", "7z", "7za"])
}

/// Formats de compression utilisables sur cette machine
pub fn available_formats() -> Vec<Format> {
    Format::ALL
        .into_iter()
        .filter(|f| match f {
            Format::Zip => true,
            Format::TarGz => tool(&["tar"]).is_some(),
            Format::TarXz => tool(&["tar"]).is_some() && (cfg!(windows) || tool(&["xz"]).is_some()),
            Format::TarZst => !cfg!(windows) && tool(&["tar"]).is_some() && tool(&["zstd"]).is_some(),
            Format::SevenZ => seven_zip().is_some(),
        })
        .collect()
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let msg = String::from_utf8_lossy(&out.stderr);
        Err(msg.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or(t!("erreur inconnue")).trim().to_string())
    }
}

#[cfg(not(test))]
fn extract_zip(src: &Path, dst: &Path) -> Result<(), String> {
    let f = fs::File::open(src).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    match z.extract(dst) {
        Ok(()) => Ok(()),
        // Méthode de compression non gérée par la crate (bzip2, zstd…) : 7-Zip ou unzip
        Err(e) => match seven_zip().or_else(|| tool(&["unzip"])) {
            Some(t) if t.to_string_lossy().contains("unzip") => run(Command::new(t).arg("-qo").arg(src).arg("-d").arg(dst)),
            Some(t) => run(Command::new(t).arg("x").arg("-y").arg(format!("-o{}", dst.display())).arg(src)),
            None => Err(e.to_string()),
        },
    }
}

#[cfg(test)]
fn extract_zip(src: &Path, dst: &Path) -> Result<(), String> {
    run(Command::new("unzip").arg("-qo").arg(src).arg("-d").arg(dst))
}

/// Extrait le contenu brut de l'archive dans `dst` (dossier existant et vide)
fn extract_raw(src: &Path, dst: &Path) -> Result<(), String> {
    match kind(src) {
        Some(Kind::Zip) => extract_zip(src, dst),
        Some(Kind::Tar) => {
            let tar = tool(&["tar"]).ok_or("l'outil tar est introuvable")?;
            run(Command::new(tar).arg("-xf").arg(src).arg("-C").arg(dst))
        }
        Some(Kind::SevenZ | Kind::Rar) => {
            if let Some(t) = seven_zip() {
                run(Command::new(t).arg("x").arg("-y").arg(format!("-o{}", dst.display())).arg(src))
            } else if let Some(t) = tool(&["bsdtar"]).or_else(|| if cfg!(windows) { tool(&["tar"]) } else { None }) {
                run(Command::new(t).arg("-xf").arg(src).arg("-C").arg(dst))
            } else if kind(src) == Some(Kind::Rar) && tool(&["unrar"]).is_some() {
                run(Command::new(tool(&["unrar"]).unwrap()).arg("x").arg("-o+").arg(src).arg(dst))
            } else {
                Err("installez 7-Zip pour ouvrir ce format (par exemple : brew install sevenzip)".into())
            }
        }
        Some(Kind::Single) => {
            let low = src.to_string_lossy().to_lowercase();
            let prog = if low.ends_with(".gz") {
                "gzip"
            } else if low.ends_with(".xz") {
                "xz"
            } else if low.ends_with(".bz2") {
                "bzip2"
            } else {
                "zstd"
            };
            let t = tool(&[prog]).ok_or_else(|| format!("l'outil {prog} est introuvable"))?;
            let out = fs::File::create(dst.join(base_name(src))).map_err(|e| e.to_string())?;
            let st = Command::new(t)
                .arg("-dc")
                .arg(src)
                .stdin(Stdio::null())
                .stdout(out)
                .stderr(Stdio::null())
                .status()
                .map_err(|e| e.to_string())?;
            if st.success() {
                Ok(())
            } else {
                Err(format!("{prog} n'a pas pu décompresser le fichier"))
            }
        }
        None => Err("ce fichier n'est pas une archive reconnue".into()),
    }
}

/// Où placer le contenu extrait
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Into_ {
    /// Comme Nautilus : un seul élément à côté de l'archive, sinon un dossier
    Smart,
    /// Toujours dans un dossier au nom de l'archive
    Folder,
}

/// Extrait `src` dans `dir` ; renvoie l'élément créé (fichier ou dossier)
pub fn extract(src: &Path, dir: &Path, how: Into_) -> Result<PathBuf, String> {
    let tmp = dir.join(format!(".{}.extraction-{}", base_name(src), std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let r = extract_raw(src, &tmp).and_then(|_| place(&tmp, src, dir, how));
    let _ = fs::remove_dir_all(&tmp);
    r
}

/// Range le contenu de `tmp` dans `dir` selon `how`
fn place(tmp: &Path, src: &Path, dir: &Path, how: Into_) -> Result<PathBuf, String> {
    let items: Vec<PathBuf> = fs::read_dir(tmp).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
    if items.is_empty() {
        return Err("l'archive est vide".into());
    }
    if how == Into_::Smart && items.len() == 1 {
        let name = items[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let dest = crate::fs_ops::unique_path(dir, &name);
        fs::rename(&items[0], &dest).map_err(|e| e.to_string())?;
        return Ok(dest);
    }
    let dest = crate::fs_ops::unique_path(dir, &base_name(src));
    fs::rename(tmp, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// Crée l'archive `dest` avec les éléments `paths` (tous dans le même dossier)
pub fn compress(paths: &[PathBuf], dest: &Path, format: Format) -> Result<(), String> {
    if format == Format::Zip {
        return zip_paths(paths, dest);
    }
    let parent = paths.first().and_then(|p| p.parent()).ok_or("rien à compresser")?;
    let names: Vec<String> = paths.iter().map(|p| crate::fs_ops::name_of(p)).collect();
    let r = match format {
        Format::SevenZ => {
            let t = seven_zip().ok_or("7-Zip est introuvable")?;
            run(Command::new(t).arg("a").arg("-y").arg(dest).args(&names).current_dir(parent))
        }
        _ => {
            let t = tool(&["tar"]).ok_or("l'outil tar est introuvable")?;
            let flag = match format {
                Format::TarGz => "-czf",
                Format::TarXz => "-cJf",
                _ => "--zstd",
            };
            let mut c = Command::new(t);
            c.current_dir(parent);
            if format == Format::TarZst {
                c.arg("--zstd").arg("-cf");
            } else {
                c.arg(flag);
            }
            // « -- » : un nom de fichier qui commence par « - » n'est pas pris pour une option
            run(c.arg(dest).arg("--").args(&names))
        }
    };
    if r.is_err() {
        let _ = fs::remove_file(dest);
    }
    r
}

#[cfg(not(test))]
fn zip_paths(paths: &[PathBuf], dest: &Path) -> Result<(), String> {
    crate::fs_ops::compress(paths, dest)
}

#[cfg(test)]
fn zip_paths(paths: &[PathBuf], dest: &Path) -> Result<(), String> {
    let parent = paths[0].parent().unwrap();
    let names: Vec<String> = paths.iter().map(|p| crate::fs_ops::name_of(p)).collect();
    run(Command::new("zip").arg("-qr").arg(dest).args(&names).current_dir(parent))
}

/// Nom proposé pour une nouvelle archive : le nom de l'élément, ou « Archive »
pub fn default_name(paths: &[PathBuf]) -> String {
    match paths {
        [one] => {
            let n = crate::fs_ops::name_of(one);
            if one.is_dir() {
                n
            } else {
                match n.rfind('.') {
                    Some(i) if i > 0 => n[..i].to_string(),
                    _ => n,
                }
            }
        }
        _ => "Archive".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fichiers-archive-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn noms_et_types() {
        assert_eq!(kind(Path::new("a/b.TAR.GZ")), Some(Kind::Tar));
        assert_eq!(kind(Path::new("x.tgz")), Some(Kind::Tar));
        assert_eq!(kind(Path::new("x.zip")), Some(Kind::Zip));
        assert_eq!(kind(Path::new("notes.txt.gz")), Some(Kind::Single));
        assert_eq!(kind(Path::new("x.7z")), Some(Kind::SevenZ));
        assert_eq!(kind(Path::new("rapport.pdf")), None);
        assert_eq!(base_name(Path::new("projet.tar.gz")), "projet");
        assert_eq!(base_name(Path::new("Cours 117.zip")), "Cours 117");
        assert_eq!(base_name(Path::new("notes.txt.gz")), "notes.txt");
        assert_eq!(base_name(Path::new(".zip")), ".zip");
        assert_eq!(default_name(&[PathBuf::from("/x/rapport.docx")]), "rapport");
        assert_eq!(default_name(&[PathBuf::from("/x/a"), PathBuf::from("/x/b")]), "Archive");
    }

    #[test]
    fn compresser_puis_extraire() {
        let d = tmp("cycle");
        let src = d.join("src");
        fs::create_dir_all(src.join("Projet/sous")).unwrap();
        fs::write(src.join("Projet/a.txt"), "bonjour").unwrap();
        fs::write(src.join("Projet/sous/b.txt"), "salut").unwrap();
        fs::write(src.join("seul.txt"), "un").unwrap();
        let out = d.join("out");
        fs::create_dir_all(&out).unwrap();

        for f in available_formats() {
            if f == Format::Zip && tool(&["zip"]).is_none() {
                continue;
            }
            // Un seul dossier : extrait tel quel à côté de l'archive
            let a = d.join(format!("un{}", f.ext()));
            compress(&[src.join("Projet")], &a, f).unwrap_or_else(|e| panic!("{f:?} : {e}"));
            let r = extract(&a, &out, Into_::Smart).unwrap();
            assert_eq!(fs::read_to_string(r.join("sous/b.txt")).unwrap(), "salut", "{f:?}");
            // Deuxième extraction : « Projet (2) », sans écraser
            let r2 = extract(&a, &out, Into_::Smart).unwrap();
            assert_eq!(r2, out.join("Projet (2)"));
            fs::remove_dir_all(&r).unwrap();
            fs::remove_dir_all(&r2).unwrap();

            // Plusieurs éléments : regroupés dans un dossier au nom de l'archive
            let b = d.join(format!("deux{}", f.ext()));
            compress(&[src.join("Projet"), src.join("seul.txt")], &b, f).unwrap();
            let r = extract(&b, &out, Into_::Smart).unwrap();
            assert_eq!(r, out.join("deux"));
            assert!(r.join("seul.txt").exists() && r.join("Projet/a.txt").exists());
            fs::remove_dir_all(&r).unwrap();

            // « Dans un dossier » même pour un seul élément
            let r = extract(&a, &out, Into_::Folder).unwrap();
            assert_eq!(r, out.join("un"));
            assert!(r.join("Projet/a.txt").exists());
            fs::remove_dir_all(&r).unwrap();
        }
        // Aucun dossier temporaire oublié
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn fichier_compresse_seul_et_erreurs() {
        let d = tmp("seul");
        fs::write(d.join("notes.txt"), "texte").unwrap();
        let st = Command::new("gzip").arg("-k").arg(d.join("notes.txt")).status().unwrap();
        assert!(st.success());
        fs::remove_file(d.join("notes.txt")).unwrap();
        let r = extract(&d.join("notes.txt.gz"), &d, Into_::Smart).unwrap();
        assert_eq!(r, d.join("notes.txt"));
        assert_eq!(fs::read_to_string(&r).unwrap(), "texte");
        // Archive abîmée : erreur, et pas de dossier temporaire laissé
        fs::write(d.join("faux.tar.gz"), "pas une archive").unwrap();
        assert!(extract(&d.join("faux.tar.gz"), &d, Into_::Smart).is_err());
        assert!(!fs::read_dir(&d).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("extraction")));
        let _ = fs::remove_dir_all(&d);
    }
}
