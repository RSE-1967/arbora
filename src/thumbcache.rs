//! Cache de miniatures freedesktop (~/.cache/thumbnails), partagé avec Nautilus.
//! Nom du fichier : MD5 de l'URI du fichier ; validité : clé PNG « Thumb::MTime ».
//! Aucune dépendance : MD5, CRC32 et lecture des blocs PNG sont écrits ici.

use std::fs;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// MD5 (RFC 1321)
// ---------------------------------------------------------------------------

pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
        14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15,
        21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64).map(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32).collect();
    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);

    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    for chunk in msg.chunks(64) {
        let m: Vec<u32> = chunk
            .chunks(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    [a0, b0, c0, d0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .map(|b| format!("{:02x}", b))
        .collect()
}

// ---------------------------------------------------------------------------
// CRC32 (blocs PNG)
// ---------------------------------------------------------------------------

pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

// ---------------------------------------------------------------------------
// URI et emplacement des miniatures
// ---------------------------------------------------------------------------

/// URI comme GLib (g_filename_to_uri) : caractères sûrs conservés, le reste en %XX.
pub fn file_uri(path: &Path) -> String {
    let s = path.to_string_lossy();
    let mut out = String::from("file://");
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric() || b"!$&'()*+,-./:=@_~".contains(&b);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .map(|c| c.join("thumbnails"))
}

/// Miniature existante et à jour, de la plus grande à la plus petite.
pub fn lookup(path: &Path, mtime: u64) -> Option<PathBuf> {
    let base = cache_dir()?;
    let name = format!("{}.png", md5_hex(file_uri(path).as_bytes()));
    for size in ["xx-large", "x-large", "large", "normal"] {
        let p = base.join(size).join(&name);
        if let Ok(bytes) = fs::read(&p) {
            match png_text(&bytes, "Thumb::MTime") {
                Some(v) if v.parse::<u64>().ok() == Some(mtime) => return Some(p),
                None => return Some(p),
                _ => {}
            }
        }
    }
    None
}

/// Valeur d'un bloc tEXt d'un PNG.
pub fn png_text(png: &[u8], key: &str) -> Option<String> {
    if png.len() < 8 || &png[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let mut i = 8;
    while i + 8 <= png.len() {
        let len = u32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]) as usize;
        let kind = &png[i + 4..i + 8];
        let start = i + 8;
        let end = start.checked_add(len)?;
        if end + 4 > png.len() {
            return None;
        }
        if kind == b"tEXt" {
            let data = &png[start..end];
            if let Some(z) = data.iter().position(|&b| b == 0) {
                if &data[..z] == key.as_bytes() {
                    return Some(String::from_utf8_lossy(&data[z + 1..]).into_owned());
                }
            }
        }
        if kind == b"IDAT" || kind == b"IEND" {
            // Les métadonnées des miniatures se trouvent avant les données d'image
            if kind == b"IEND" {
                return None;
            }
        }
        i = end + 4;
    }
    None
}

/// Ajoute des blocs tEXt juste après l'en-tête IHDR d'un PNG.
pub fn png_add_text(png: &[u8], entries: &[(&str, &str)]) -> Option<Vec<u8>> {
    if png.len() < 33 || &png[..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    let ihdr_end = 8 + 8 + 13 + 4;
    let mut out = png[..ihdr_end].to_vec();
    for (k, v) in entries {
        let mut data = Vec::new();
        data.extend_from_slice(k.as_bytes());
        data.push(0);
        data.extend_from_slice(v.as_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut chunk = b"tEXt".to_vec();
        chunk.extend_from_slice(&data);
        out.extend_from_slice(&chunk);
        out.extend_from_slice(&crc32(&chunk).to_be_bytes());
    }
    out.extend_from_slice(&png[ihdr_end..]);
    Some(out)
}

/// Enregistre une miniature (PNG déjà encodé) dans le cache commun, selon la norme.
pub fn store(path: &Path, mtime: u64, png: &[u8], size_dir: &str) -> Option<PathBuf> {
    let uri = file_uri(path);
    let mtime_s = mtime.to_string();
    let data = png_add_text(png, &[("Thumb::URI", &uri), ("Thumb::MTime", &mtime_s), ("Software", "Arbora")])?;
    let dir = cache_dir()?.join(size_dir);
    fs::create_dir_all(&dir).ok()?;
    let name = format!("{}.png", md5_hex(uri.as_bytes()));
    let tmp = dir.join(format!(".{}.{}", name, std::process::id()));
    fs::write(&tmp, &data).ok()?;
    let target = dir.join(name);
    fs::rename(&tmp, &target).ok()?;
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"The quick brown fox jumps over the lazy dog"), "9e107d9d372bb6826bd81d3542a419d6");
        assert_eq!(md5_hex(&[b'a'; 200]), "887f30b43b2867f4a9accceee7d16e6c");
        let u = file_uri(Path::new("/home/u/Mes cours/été.pdf"));
        assert_eq!(md5_hex(u.as_bytes()), "ffa1d03cb7bdef4f5b6aa3c8dacda7a3");
    }

    #[test]
    fn uri() {
        assert_eq!(file_uri(Path::new("/home/u/Mes cours/été.pdf")), "file:///home/u/Mes%20cours/%C3%A9t%C3%A9.pdf");
        assert_eq!(file_uri(Path::new("/a/b(1)+c,d.txt")), "file:///a/b(1)+c,d.txt");
        // Référence : GLib.filename_to_uri
        assert_eq!(file_uri(Path::new("/a/b(1)+c,d $#?%[x];.txt")), "file:///a/b(1)+c,d%20$%23%3F%25%5Bx%5D%3B.txt");
    }

    #[test]
    fn png() {
        // PNG minimal 1x1
        let mut p = b"\x89PNG\r\n\x1a\n".to_vec();
        let ihdr: [u8; 13] = [0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0];
        p.extend_from_slice(&13u32.to_be_bytes());
        let mut c = b"IHDR".to_vec();
        c.extend_from_slice(&ihdr);
        p.extend_from_slice(&c);
        p.extend_from_slice(&crc32(&c).to_be_bytes());
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"IEND");
        p.extend_from_slice(&crc32(b"IEND").to_be_bytes());
        assert_eq!(crc32(b"IEND"), 0xae426082);
        let q = png_add_text(&p, &[("Thumb::MTime", "1700000000"), ("Thumb::URI", "file:///x")]).unwrap();
        assert_eq!(png_text(&q, "Thumb::MTime").as_deref(), Some("1700000000"));
        assert_eq!(png_text(&q, "Thumb::URI").as_deref(), Some("file:///x"));
        assert_eq!(png_text(&q, "Autre"), None);
    }
}
