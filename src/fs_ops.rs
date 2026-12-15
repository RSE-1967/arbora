//! Opérations sur le système de fichiers : lecture des dossiers, tailles et dates,
//! corbeille (norme freedesktop sous Linux, corbeille du système ailleurs), copie,
//! compression ZIP, ouverture avec l'application par défaut.
//!
//! Aucune fonction de ce module ne touche à l'interface : elles peuvent toutes être
//! appelées depuis un fil de travail.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::kinds::FileKind;

/// Un élément affiché dans la vue principale.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    /// Clé de tri et de recherche (minuscules, sans accents), calculée une fois
    pub key: String,
    pub is_dir: bool,
    /// Fichier caché (nom commençant par un point, ou attribut caché de Windows),
    /// affiché atténué quand les fichiers cachés sont visibles
    pub hidden: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub child_count: Option<usize>,
    pub modified: Option<SystemTime>,
    pub kind: FileKind,
    /// Étiquettes (attribut user.xdg.tags, flux NTFS ou index local)
    pub tags: Vec<String>,
}

pub fn read_dir(dir: &Path, show_hidden: bool) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    // Un seul essai d'attribut étendu par dossier sur un support qui n'en a pas
    let mut tag_reader = crate::tags::DirReader::default();
    for item in fs::read_dir(dir)? {
        let item = match item {
            Ok(i) => i,
            Err(_) => continue,
        };
        let name = item.file_name().to_string_lossy().into_owned();
        let hidden = name.starts_with('.') || is_hidden_attr(&item);
        if !show_hidden && hidden {
            continue;
        }
        let path = item.path();
        let is_symlink = item.file_type().map(|t| t.is_symlink()).unwrap_or(false);
        // fs::metadata suit les liens symboliques ; en cas de lien cassé on se rabat sur le lien lui-même.
        let meta = fs::metadata(&path).or_else(|_| item.metadata());
        let (is_dir, size, modified) = match &meta {
            Ok(m) => (m.is_dir(), m.len(), m.modified().ok()),
            Err(_) => (false, 0, None),
        };
        // Le nombre d'éléments des sous-dossiers est compté plus tard, en arrière-plan
        let child_count = None;
        let kind = FileKind::from_path(&path, is_dir);
        let tags = tag_reader.read(&path);
        out.push(Entry {
            path,
            key: crate::natural::sort_key(&name),
            name,
            is_dir,
            hidden,
            is_symlink,
            size,
            child_count,
            modified,
            kind,
            tags,
        });
    }
    Ok(out)
}

/// Attribut « caché » de Windows (les fichiers commençant par un point suffisent ailleurs).
#[cfg(windows)]
fn is_hidden_attr(item: &fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    item.metadata().map(|m| m.file_attributes() & (HIDDEN | SYSTEM) != 0).unwrap_or(false)
}

#[cfg(not(windows))]
fn is_hidden_attr(_item: &fs::DirEntry) -> bool {
    false
}

/// Disques et volumes : (nom, chemin, amovible)
pub fn drives() -> Vec<(String, PathBuf, bool)> {
    let mut v = Vec::new();
    #[cfg(windows)]
    {
        for l in b'C'..=b'Z' {
            let p = PathBuf::from(format!("{}:\\", l as char));
            if p.exists() {
                v.push((tf!("Disque ({}:)", l as char), p, l != b'C'));
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        v.push(("Macintosh HD".to_string(), PathBuf::from("/"), false));
        if let Ok(rd) = fs::read_dir("/Volumes") {
            for e in rd.flatten() {
                let p = e.path();
                // Le disque système apparaît aussi comme lien dans /Volumes
                if fs::read_link(&p).is_err() {
                    v.push((e.file_name().to_string_lossy().into_owned(), p, true));
                }
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        v.push((t!("Système de fichiers").to_string(), PathBuf::from("/"), false));
        let user = std::env::var("USER").unwrap_or_default();
        // Clés USB et disques montés (Fedora/Bluefin : /run/media/<utilisateur>, Ubuntu : /media/<utilisateur>)
        for base in [format!("/run/media/{user}"), format!("/media/{user}")] {
            if let Ok(rd) = fs::read_dir(&base) {
                for e in rd.flatten() {
                    if e.path().is_dir() {
                        v.push((e.file_name().to_string_lossy().into_owned(), e.path(), true));
                    }
                }
            }
        }
    }
    v
}

/// Nombre d'éléments d'un dossier (affichés dans la colonne Taille)
pub fn count_children(dir: &Path, show_hidden: bool) -> Option<usize> {
    fs::read_dir(dir).ok().map(|r| {
        r.filter_map(|e| e.ok())
            .filter(|e| show_hidden || !e.file_name().to_string_lossy().starts_with('.'))
            .count()
    })
}

/// Taille lisible, en unités décimales comme GNOME Fichiers (1 Ko = 1000 octets).
pub fn human_size(bytes: u64) -> String {
    if bytes < 1000 {
        return tf!("{} octets", bytes);
    }
    let units = crate::i18n::size_units();
    let mut v = bytes as f64 / 1000.0;
    let mut u = 0;
    while v >= 1000.0 && u < units.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    format!("{:.1} {}", v, units[u])
}

pub fn format_time(t: Option<SystemTime>) -> String {
    match t {
        Some(t) => {
            let dt: chrono::DateTime<chrono::Local> = t.into();
            dt.format(crate::i18n::datetime_format()).to_string()
        }
        None => "-".into(),
    }
}

/// Date comme Nautilus : « 17:34 », « Hier », « 3 nov. », ou format détaillé.
pub fn format_time_gnome(t: Option<SystemTime>, clock_24h: bool, detailed: bool) -> String {
    use chrono::{Datelike, Timelike};
    let Some(t) = t else {
        return "-".into();
    };
    let dt: chrono::DateTime<chrono::Local> = t.into();
    // « Aujourd'hui » et « hier » ne sont recalculés que toutes les 30 secondes
    thread_local! {
        static JOURS: std::cell::Cell<Option<(std::time::Instant, (i32, u32, u32), (i32, u32, u32))>> =
            const { std::cell::Cell::new(None) };
    }
    let (today, yesterday) = JOURS.with(|c| match c.get() {
        Some((at, t, y)) if at.elapsed().as_secs() < 30 => (t, y),
        _ => {
            let now = chrono::Local::now();
            let yest = now - chrono::Duration::days(1);
            let t = (now.year(), now.month(), now.day());
            let y = (yest.year(), yest.month(), yest.day());
            c.set(Some((std::time::Instant::now(), t, y)));
            (t, y)
        }
    });
    crate::gnome::nautilus_date((dt.year(), dt.month(), dt.day(), dt.hour(), dt.minute()), today, yesterday, clock_24h, detailed)
}

pub fn mtime_secs(t: Option<SystemTime>) -> u64 {
    t.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0)
}

/// Élément isolé (pour la liste des fichiers récents).
pub fn entry_for(path: &Path) -> Option<Entry> {
    let meta = fs::metadata(path).ok()?;
    let is_dir = meta.is_dir();
    Some(Entry {
        path: path.to_path_buf(),
        name: name_of(path),
        key: crate::natural::sort_key(&name_of(path)),
        is_dir,
        hidden: name_of(path).starts_with('.'),
        is_symlink: fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false),
        size: meta.len(),
        child_count: None,
        modified: meta.modified().ok(),
        kind: FileKind::from_path(path, is_dir),
        tags: crate::tags::read(path),
    })
}

pub fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

/// Chemin libre dans `dir` : "nom.ext", puis "nom (2).ext", "nom (3).ext", etc.
pub fn unique_path(dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() && fs::symlink_metadata(&candidate).is_err() {
        return candidate;
    }
    let (stem, ext) = match file_name.rfind('.') {
        Some(i) if i > 0 => (&file_name[..i], &file_name[i..]),
        _ => (file_name, ""),
    };
    let mut n = 2u32;
    loop {
        let c = dir.join(format!("{} ({}){}", stem, n, ext));
        if !c.exists() {
            return c;
        }
        n += 1;
    }
}

pub fn copy_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.is_dir() {
        fs::create_dir_all(dst)?;
        for e in fs::read_dir(src)? {
            let e = e?;
            copy_recursive(&e.path(), &dst.join(e.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(src, dst).map(|_| ())
    }
}

pub fn move_path(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        // Déplacement entre deux disques : copie puis suppression.
        Err(_) => {
            copy_recursive(src, dst)?;
            remove_path(src)
        }
    }
}

fn remove_path(p: &Path) -> io::Result<()> {
    if fs::symlink_metadata(p)?.is_dir() {
        fs::remove_dir_all(p)
    } else {
        fs::remove_file(p)
    }
}

// ---------------------------------------------------------------------------
// Corbeille (spécification freedesktop.org, compatible avec GNOME Fichiers)
// ---------------------------------------------------------------------------

/// Corbeille freedesktop, que l'on peut parcourir (Linux uniquement).
/// Sous Windows et macOS, la corbeille du système est utilisée sans être affichée.
/// Calculé une seule fois : la vue le demande à chaque image.
pub fn trash_dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if cfg!(all(unix, not(target_os = "macos"))) {
            dirs::data_dir().map(|d| d.join("Trash"))
        } else {
            None
        }
    })
    .clone()
}

pub fn trash_files_dir() -> Option<PathBuf> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| trash_dir().map(|t| t.join("files"))).clone()
}

#[cfg(any(windows, target_os = "macos"))]
pub fn move_to_trash(path: &Path) -> io::Result<Option<PathBuf>> {
    trash::delete(path).map(|_| None).map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))
}

#[cfg(not(any(windows, target_os = "macos")))]
/// Met à la corbeille et renvoie l'emplacement dans la corbeille (pour pouvoir annuler)
pub fn move_to_trash(path: &Path) -> io::Result<Option<PathBuf>> {
    let trash = trash_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, t!("corbeille introuvable")))?;
    let files = trash.join("files");
    let info = trash.join("info");
    fs::create_dir_all(&files)?;
    fs::create_dir_all(&info)?;

    let name = name_of(path);
    let target = unique_path(&files, &name);
    let tname = name_of(&target);
    let abs = path
        .parent()
        .and_then(|p| fs::canonicalize(p).ok())
        .map(|p| p.join(&name))
        .unwrap_or_else(|| path.to_path_buf());
    let date = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    let info_file = info.join(format!("{}.trashinfo", tname));
    fs::write(
        &info_file,
        format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            percent_encode(&abs.to_string_lossy()),
            date
        ),
    )?;
    if let Err(e) = fs::rename(path, &target) {
        let _ = fs::remove_file(&info_file);
        return Err(e);
    }
    Ok(Some(target))
}

/// Vide la corbeille et renvoie le nombre d'éléments supprimés.
/// Sous Linux, la corbeille freedesktop est partagée avec Nautilus : elle est vidée aussi.
pub fn empty_trash() -> io::Result<usize> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let Some(t) = trash_dir() else { return Ok(0) };
        let mut n = 0;
        let mut first_err = None;
        for sub in ["files", "info"] {
            let Ok(rd) = fs::read_dir(t.join(sub)) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                let is_dir = e.file_type().map(|f| f.is_dir()).unwrap_or(false);
                let r = if is_dir { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
                match r {
                    Ok(()) if sub == "files" => n += 1,
                    Ok(()) => {}
                    Err(e) => {
                        first_err.get_or_insert(e);
                    }
                }
            }
        }
        let _ = fs::remove_file(t.join("directorysizes"));
        match first_err {
            Some(e) if n == 0 => Err(e),
            _ => Ok(n),
        }
    }
    #[cfg(windows)]
    {
        let items = trash::os_limited::list().map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        let n = items.len();
        trash::os_limited::purge_all(items).map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        Ok(n)
    }
    #[cfg(target_os = "macos")]
    {
        Err(io::Error::new(io::ErrorKind::Unsupported, t!("videz la corbeille depuis le Finder")))
    }
}

/// Suppression définitive (utilisée depuis la corbeille).
pub fn delete_permanently(path: &Path) -> io::Result<()> {
    remove_path(path)?;
    if let (Some(files), Some(trash)) = (trash_files_dir(), trash_dir()) {
        if path.parent() == Some(files.as_path()) {
            let info = trash.join("info").join(format!("{}.trashinfo", name_of(path)));
            let _ = fs::remove_file(info);
        }
    }
    Ok(())
}

#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn percent_encode(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                o.push(b as char)
            }
            _ => o.push_str(&format!("%{:02X}", b)),
        }
    }
    o
}

/// Ouvre un fichier avec l'application par défaut du système.
/// Ouvre avec l'application par défaut du système. Sous Windows, une erreur de genre
/// `Unsupported` signale qu'aucune application n'est associée au type de fichier.
pub fn open_default(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        win_shell::open(path)
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(path).spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(path).spawn().map(|_| ())
    }
}

/// Windows : ShellExecuteW, comme un double clic dans l'Explorateur. Plus sûr que
/// « explorer chemin », qui ouvre parfois un dossier au lieu du fichier (virgules,
/// chemins longs) et ne dit jamais si l'ouverture a échoué.
#[cfg(target_os = "windows")]
mod win_shell {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            hwnd: *mut std::ffi::c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    const SW_SHOWNORMAL: i32 = 1;
    /// Aucune application associée, ou association incomplète
    const SE_ERR_NOASSOC: isize = 31;
    const SE_ERR_ASSOCINCOMPLETE: isize = 27;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn open(path: &Path) -> io::Result<()> {
        let file = wide(path.as_os_str());
        let verb = wide(std::ffi::OsStr::new("open"));
        let dir = path.parent().map(|d| wide(d.as_os_str()));
        let r = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
                SW_SHOWNORMAL,
            )
        };
        // Plus de 32 : réussi ; sinon un code d'erreur
        match r {
            r if r > 32 => Ok(()),
            SE_ERR_NOASSOC | SE_ERR_ASSOCINCOMPLETE => Err(io::Error::new(io::ErrorKind::Unsupported, "no association")),
            2 | 3 => Err(io::Error::from(io::ErrorKind::NotFound)),
            5 => Err(io::Error::from(io::ErrorKind::PermissionDenied)),
            r => Err(io::Error::other(format!("ShellExecute {r}"))),
        }
    }
}

// ---------------------------------------------------------------------------
// Compresser, restaurer, taille d'un dossier
// ---------------------------------------------------------------------------

/// Crée une archive ZIP contenant les éléments (dossiers compris, récursivement).
pub fn compress(paths: &[PathBuf], dest: &Path) -> Result<(), String> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    let file = fs::File::create(dest).map_err(|e| e.to_string())?;
    let mut zw = zip::ZipWriter::new(file);

    fn add(zw: &mut zip::ZipWriter<fs::File>, path: &Path, name: &str) -> Result<(), String> {
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if meta.is_dir() {
            zw.add_directory(format!("{name}/"), opts).map_err(|e| e.to_string())?;
            let mut items: Vec<_> = fs::read_dir(path).map_err(|e| e.to_string())?.flatten().collect();
            items.sort_by_key(|e| e.file_name());
            for e in items {
                let child = format!("{name}/{}", e.file_name().to_string_lossy());
                add(zw, &e.path(), &child)?;
            }
        } else if meta.is_file() {
            zw.start_file(name, opts).map_err(|e| e.to_string())?;
            let mut f = fs::File::open(path).map_err(|e| e.to_string())?;
            std::io::copy(&mut f, zw).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    for p in paths {
        add(&mut zw, p, &name_of(p))?;
    }
    zw.finish().map_err(|e| e.to_string())?;
    let _ = std::io::stdout().flush();
    Ok(())
}

/// Remet un élément de la corbeille à son emplacement d'origine. Renvoie le nouveau chemin.
pub fn restore_from_trash(path: &Path) -> Result<PathBuf, String> {
    let trash = trash_dir().ok_or(t!("corbeille introuvable"))?;
    let info = trash.join("info").join(format!("{}.trashinfo", name_of(path)));
    let text = fs::read_to_string(&info).map_err(|_| t!("emplacement d'origine inconnu").to_string())?;
    let orig = text
        .lines()
        .find_map(|l| l.strip_prefix("Path="))
        .map(percent_decode)
        .ok_or(t!("emplacement d'origine inconnu"))?;
    let orig = PathBuf::from(orig);
    let parent = orig.parent().ok_or(t!("emplacement d'origine invalide"))?.to_path_buf();
    fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
    let target = if orig.exists() { unique_path(&parent, &name_of(&orig)) } else { orig };
    move_path(path, &target).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(info);
    Ok(target)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h = (b[i + 1] as char).to_digit(16);
            let l = (b[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (h, l) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// (fichiers, dossiers, octets) d'un dossier, récursivement
pub fn dir_stats(path: &Path) -> (u64, u64, u64) {
    let (mut files, mut dirs, mut bytes) = (0u64, 0u64, 0u64);
    let mut stack = vec![path.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                dirs += 1;
                stack.push(e.path());
            } else {
                files += 1;
                bytes += m.len();
            }
        }
    }
    (files, dirs, bytes)
}
