//! Encodages des fichiers texte pour l'éditeur d'Arbora : reconnaissance à la lecture,
//! conversion à l'enregistrement. Sans dépendance.
//!
//! Lecture : marque d'ordre (BOM) UTF-8 ou UTF-16, sinon UTF-8 si le texte est valide,
//! sinon Windows-1252 (qui contient ISO-8859-1 et les guillemets de Word). Fins de ligne
//! LF, CRLF (Windows) ou CR (ancien Mac) reconnues, puis ramenées à LF pour l'édition.
//!
//! Arbora — créé par Roberto Segalla (RSE).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Latin1,
    Windows1252,
}

impl Encoding {
    pub const ALL: [Encoding; 6] =
        [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be, Encoding::Latin1, Encoding::Windows1252];

    /// Nom affiché (le même dans toutes les langues)
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf8Bom => "UTF-8 BOM",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Latin1 => "ISO-8859-1",
            Encoding::Windows1252 => "Windows-1252",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eol {
    Lf,
    CrLf,
    Cr,
}

impl Eol {
    pub const ALL: [Eol; 3] = [Eol::Lf, Eol::CrLf, Eol::Cr];

    pub fn label(self) -> &'static str {
        match self {
            Eol::Lf => "LF",
            Eol::CrLf => "CRLF",
            Eol::Cr => "CR",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Eol::Lf => "\n",
            Eol::CrLf => "\r\n",
            Eol::Cr => "\r",
        }
    }
}

/// Texte lu, prêt à éditer (fins de ligne en LF)
#[derive(Debug, PartialEq)]
pub struct Decoded {
    pub text: String,
    pub encoding: Encoding,
    pub eol: Eol,
}

/// Caractères 0x80 à 0x9F de Windows-1252 (0 : non défini, gardé tel quel)
const CP1252: [u16; 32] = [
    0x20AC, 0, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0, 0x017D, 0, 0, 0x2018,
    0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0, 0x017E, 0x0178,
];

fn utf16(bytes: &[u8], le: bool) -> String {
    let units: Vec<u16> =
        bytes.chunks_exact(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }).collect();
    String::from_utf16_lossy(&units)
}

/// UTF-16 sans marque : beaucoup d'octets nuls, tous du même côté
fn guess_utf16(bytes: &[u8]) -> Option<bool> {
    if bytes.len() < 4 || bytes.len() % 2 != 0 {
        return None;
    }
    let n = bytes.len() / 2;
    let even = bytes.iter().step_by(2).filter(|b| **b == 0).count();
    let odd = bytes.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    if odd * 10 > n * 4 && even == 0 {
        Some(true)
    } else if even * 10 > n * 4 && odd == 0 {
        Some(false)
    } else {
        None
    }
}

/// Le contenu ressemble-t-il à un fichier binaire (image, programme) ?
pub fn looks_binary(bytes: &[u8]) -> bool {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) || guess_utf16(bytes).is_some() {
        return false;
    }
    bytes.iter().take(8000).any(|b| *b == 0)
}

/// Fins de ligne majoritaires
fn detect_eol(text: &str) -> Eol {
    let crlf = text.matches("\r\n").count();
    let cr = text.matches('\r').count() - crlf;
    let lf = text.matches('\n').count() - crlf;
    if crlf > lf && crlf >= cr {
        Eol::CrLf
    } else if cr > lf && cr > crlf {
        Eol::Cr
    } else {
        Eol::Lf
    }
}

pub fn decode(bytes: &[u8]) -> Decoded {
    let (raw, encoding) = if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        (String::from_utf8_lossy(rest).into_owned(), Encoding::Utf8Bom)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        (utf16(rest, true), Encoding::Utf16Le)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        (utf16(rest, false), Encoding::Utf16Be)
    } else if let Some(le) = guess_utf16(bytes) {
        // Avant UTF-8 : des octets nuls forment aussi de l'UTF-8 valide
        (utf16(bytes, le), if le { Encoding::Utf16Le } else { Encoding::Utf16Be })
    } else if let Ok(s) = std::str::from_utf8(bytes) {
        (s.to_string(), Encoding::Utf8)
    } else {
        let s = bytes
            .iter()
            .map(|&b| match b {
                0x80..=0x9F if CP1252[(b - 0x80) as usize] != 0 => char::from_u32(CP1252[(b - 0x80) as usize] as u32).unwrap_or('?'),
                _ => b as char,
            })
            .collect();
        (s, Encoding::Windows1252)
    };
    let eol = detect_eol(&raw);
    let text = raw.replace("\r\n", "\n").replace('\r', "\n");
    Decoded { text, encoding, eol }
}

/// Octets à écrire, et nombre de caractères remplacés par « ? » parce que
/// l'encodage choisi ne les connaît pas
pub fn encode(text: &str, encoding: Encoding, eol: Eol) -> (Vec<u8>, usize) {
    let text = if eol == Eol::Lf { text.to_string() } else { text.replace('\n', eol.as_str()) };
    let mut lost = 0;
    let bytes = match encoding {
        Encoding::Utf8 => text.into_bytes(),
        Encoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        Encoding::Utf16Le => [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(|u| u.to_le_bytes())).collect(),
        Encoding::Utf16Be => [0xFE, 0xFF].into_iter().chain(text.encode_utf16().flat_map(|u| u.to_be_bytes())).collect(),
        Encoding::Latin1 => text
            .chars()
            .map(|c| {
                if (c as u32) < 0x100 {
                    c as u8
                } else {
                    lost += 1;
                    b'?'
                }
            })
            .collect(),
        Encoding::Windows1252 => text
            .chars()
            .map(|c| {
                let u = c as u32;
                if u < 0x80 || (0xA0..0x100).contains(&u) {
                    u as u8
                } else if let Some(i) = CP1252.iter().position(|&x| x as u32 == u && x != 0) {
                    0x80 + i as u8
                } else if (0x80..0xA0).contains(&u) {
                    // Octet non défini lu tel quel : rendu tel quel
                    u as u8
                } else {
                    lost += 1;
                    b'?'
                }
            })
            .collect(),
    };
    (bytes, lost)
}

/// Nombre de caractères que l'encodage ne sait pas écrire
pub fn unencodable(text: &str, encoding: Encoding) -> usize {
    encode(text, encoding, Eol::Lf).1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aller_retour() {
        let t = "Été à Genève : 1'234.50 CHF – « guillemets » €\nligne 2\n";
        for enc in Encoding::ALL {
            for eol in Eol::ALL {
                let (bytes, lost) = encode(t, enc, eol);
                let d = decode(&bytes);
                if enc == Encoding::Latin1 {
                    // « – » et « € » n'existent pas en ISO-8859-1 ; relu comme Windows-1252
                    assert_eq!(lost, 2);
                    assert_eq!(d.encoding, Encoding::Windows1252);
                    continue;
                }
                assert_eq!(lost, 0, "{enc:?}");
                assert_eq!(d.text, t, "{enc:?} {eol:?}");
                assert_eq!(d.eol, eol, "{enc:?} {eol:?}");
                let want = if enc == Encoding::Latin1 { Encoding::Windows1252 } else { enc };
                assert_eq!(d.encoding, want);
            }
        }
    }

    #[test]
    fn reconnaissance() {
        // Ancien fichier Windows : é = 0xE9, guillemet ’ = 0x92, CRLF
        let d = decode(b"caf\xE9 l\x92\xE9t\xE9\r\nfin");
        assert_eq!(d.text, "café l’été\nfin");
        assert_eq!(d.encoding, Encoding::Windows1252);
        assert_eq!(d.eol, Eol::CrLf);
        // UTF-16 LE sans marque (exports de certains programmes)
        let raw: Vec<u8> = "Bonjour".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(decode(&raw).text, "Bonjour");
        assert!(!looks_binary(&raw));
        assert!(looks_binary(b"PNG\x00\x01\x02\x00\x00data"));
        assert_eq!(decode(b"").text, "");
        assert_eq!(decode(b"a\rb\rc").eol, Eol::Cr);
    }

    #[test]
    fn caracteres_perdus() {
        assert_eq!(unencodable("emoji 😀 et €", Encoding::Windows1252), 1);
        assert_eq!(unencodable("emoji 😀 et €", Encoding::Utf8), 0);
        assert_eq!(encode("😀", Encoding::Latin1, Eol::Lf).0, b"?");
    }
}
