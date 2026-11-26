//! Tri « naturel » des noms de fichiers, comme Nautilus :
//! « photo2 » vient avant « photo10 », les majuscules et les accents courants
//! sont ignorés (« École » est rangé avec « ecole »).
//!
//! La clé est calculée une seule fois par fichier, à la lecture du dossier.
//! Trier 10 000 fichiers ne demande ainsi plus aucune allocation.

use std::cmp::Ordering;

/// Clé de tri et de recherche : minuscules, sans accents.
pub fn sort_key(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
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
            c if c.is_ascii() => out.push(c.to_ascii_lowercase()),
            c => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// Compare deux clés : les suites de chiffres sont comparées comme des nombres.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            // Fin des deux nombres
            let (si, sj) = (i, j);
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            // Sans les zéros de tête, le nombre le plus long est le plus grand
            let na = trim_zeros(&a[si..i]);
            let nb = trim_zeros(&b[sj..j]);
            let o = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if o != Ordering::Equal {
                return o;
            }
            // « 007 » après « 7 »
            let o = (i - si).cmp(&(j - sj));
            if o != Ordering::Equal {
                return o;
            }
        } else {
            if a[i] != b[j] {
                return a[i].cmp(&b[j]);
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let n = d.iter().take_while(|&&c| c == b'0').count();
    &d[n.min(d.len().saturating_sub(1))..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(v: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
        v.sort_by(|a, b| compare(&sort_key(a), &sort_key(b)));
        v
    }

    #[test]
    fn nombres() {
        assert_eq!(sorted(&["photo10.jpg", "photo2.jpg", "photo1.jpg"]), ["photo1.jpg", "photo2.jpg", "photo10.jpg"]);
        assert_eq!(sorted(&["v1.10", "v1.9", "v1.2"]), ["v1.2", "v1.9", "v1.10"]);
        assert_eq!(compare("7", "007"), Ordering::Less);
        assert_eq!(compare("a0", "a00"), Ordering::Less);
        assert_eq!(compare("a", "a1"), Ordering::Less);
        assert_eq!(compare("abc", "abc"), Ordering::Equal);
    }

    #[test]
    fn accents_et_majuscules() {
        assert_eq!(sort_key("École Œuvre"), "ecole oeuvre");
        assert_eq!(sorted(&["Zèbre", "élève", "Banane"]), ["Banane", "élève", "Zèbre"]);
        assert!(sort_key("Rapport Été").contains(&sort_key("ete")));
    }
}
