//! Tri des noms de fichiers identique à GNOME Fichiers (Nautilus) : voir `compare`.
//!
//! `sort_key` (minuscules, sans accents) sert à la recherche ; il est calculé une
//! seule fois par fichier, à la lecture du dossier. `compare` travaille sur les noms
//! d'origine, sans allocation dans le cas courant.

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

/// Une lettre sans accent ni majuscule (« Œ » donne deux lettres : « oe »)
fn fold(c: char) -> ([char; 2], usize) {
    let one = |x| ([x, '\0'], 1);
    match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => one('a'),
        'ç' | 'Ç' => one('c'),
        'è' | 'é' | 'ê' | 'ë' | 'È' | 'É' | 'Ê' | 'Ë' => one('e'),
        'ì' | 'í' | 'î' | 'ï' | 'Ì' | 'Í' | 'Î' | 'Ï' => one('i'),
        'ñ' | 'Ñ' => one('n'),
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' => one('o'),
        'ù' | 'ú' | 'û' | 'ü' | 'Ù' | 'Ú' | 'Û' | 'Ü' => one('u'),
        'ÿ' | 'Ÿ' => one('y'),
        'œ' | 'Œ' => (['o', 'e'], 2),
        'æ' | 'Æ' => (['a', 'e'], 2),
        'ß' => (['s', 's'], 2),
        c if c.is_ascii() => one(c.to_ascii_lowercase()),
        c => one(c.to_lowercase().next().unwrap_or(c)),
    }
}

/// Morceau d'un nom, comme dans GLib : un point, un nombre, ou du texte entre les deux
#[derive(Clone, Copy)]
enum Seg<'a> {
    Dot,
    Num(&'a str),
    Text(&'a str),
}

impl Seg<'_> {
    /// Ordre de GLib : point, puis nombre, puis texte
    fn rank(&self) -> u8 {
        match self {
            Seg::Dot => 0,
            Seg::Num(_) => 1,
            Seg::Text(_) => 2,
        }
    }
}

/// Découpe un nom en morceaux, sans allocation
struct Segs<'a>(&'a str);

impl<'a> Iterator for Segs<'a> {
    type Item = Seg<'a>;
    fn next(&mut self) -> Option<Seg<'a>> {
        let s = self.0;
        let first = s.as_bytes().first()?;
        let end = if *first == b'.' {
            1
        } else if first.is_ascii_digit() {
            s.bytes().position(|b| !b.is_ascii_digit()).unwrap_or(s.len())
        } else {
            s.bytes().position(|b| b == b'.' || b.is_ascii_digit()).unwrap_or(s.len())
        };
        let (head, rest) = s.split_at(end);
        self.0 = rest;
        Some(match *first {
            b'.' => Seg::Dot,
            b if b.is_ascii_digit() => Seg::Num(head),
            _ => Seg::Text(head),
        })
    }
}

/// Nombres : valeur, puis « 7 » avant « 007 »
fn cmp_num(a: &str, b: &str) -> Ordering {
    let (ta, tb) = (trim_zeros(a.as_bytes()), trim_zeros(b.as_bytes()));
    ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb)).then_with(|| a.len().cmp(&b.len()))
}

/// Texte, par niveaux comme la locale de GNOME (glibc) :
/// 1. les lettres seules, sans accents ni majuscules : espaces, tirets, « _ », « @ »…
///    ne comptent pas (« _Modèles » se range avec les M) ;
/// 2. les accents (« e » avant « é ») ;
/// 3. la casse (minuscule avant majuscule) ;
/// 4. le texte exact (ponctuation comprise).
fn cmp_text(a: &str, b: &str) -> Ordering {
    let prim = |s: &str| {
        s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| {
            let (v, n) = fold(c);
            v.into_iter().take(n)
        }).collect::<SmallKey>()
    };
    // Les niveaux 2 à 4 ne servent qu'en cas d'égalité : calculés seulement alors
    prim(a)
        .cmp(&prim(b))
        .then_with(|| {
            let acc = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect::<SmallKey>();
            acc(a).cmp(&acc(b))
        })
        .then_with(|| {
            let case = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).map(|c| c.is_uppercase()).collect::<Vec<bool>>();
            case(a).cmp(&case(b))
        })
        .then_with(|| a.cmp(b))
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let n = d.iter().take_while(|&&c| c == b'0').count();
    &d[n.min(d.len().saturating_sub(1))..]
}

/// Comparaison des lettres sans allocation dans le cas courant (noms courts)
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct SmallKey(pile::Buf);

impl FromIterator<char> for SmallKey {
    fn from_iter<I: IntoIterator<Item = char>>(it: I) -> Self {
        SmallKey(pile::Buf::from_iter(it))
    }
}

/// Tampon de caractères sur la pile (64 au plus), puis sur le tas au-delà
mod pile {
    use std::cmp::Ordering;

    pub enum Buf {
        Stack([char; 64], usize),
        Heap(Vec<char>),
    }

    impl Buf {
        fn as_slice(&self) -> &[char] {
            match self {
                Buf::Stack(a, n) => &a[..*n],
                Buf::Heap(v) => v,
            }
        }
    }

    impl FromIterator<char> for Buf {
        fn from_iter<I: IntoIterator<Item = char>>(it: I) -> Self {
            let mut a = ['\0'; 64];
            let mut n = 0;
            let mut it = it.into_iter();
            for c in it.by_ref() {
                if n == 64 {
                    let mut v = a.to_vec();
                    v.push(c);
                    v.extend(it);
                    return Buf::Heap(v);
                }
                a[n] = c;
                n += 1;
            }
            Buf::Stack(a, n)
        }
    }

    impl PartialEq for Buf {
        fn eq(&self, o: &Self) -> bool {
            self.as_slice() == o.as_slice()
        }
    }
    impl Eq for Buf {}
    impl PartialOrd for Buf {
        fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
            Some(self.cmp(o))
        }
    }
    impl Ord for Buf {
        fn cmp(&self, o: &Self) -> Ordering {
            self.as_slice().cmp(o.as_slice())
        }
    }
}

/// Compare deux noms de fichiers comme GNOME Fichiers (Nautilus), qui utilise
/// `g_utf8_collate_key_for_filename` de GLib : le nom est coupé en morceaux (points,
/// nombres, texte) ; les nombres se comparent par leur valeur (« photo2 » avant
/// « photo10 »), le point vient avant tout (« rapport.pdf » avant « rapport-2.pdf »),
/// et le texte suit la locale : majuscules, accents et ponctuation ne départagent
/// qu'en dernier.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (mut sa, mut sb) = (Segs(a), Segs(b));
    loop {
        match (sa.next(), sb.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let o = x.rank().cmp(&y.rank()).then_with(|| match (x, y) {
                    (Seg::Num(p), Seg::Num(q)) => cmp_num(p, q),
                    (Seg::Text(p), Seg::Text(q)) => cmp_text(p, q),
                    _ => Ordering::Equal,
                });
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(v: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
        v.sort_by(|a, b| compare(a, b));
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
        // L'accent départage avant la casse ; minuscule avant majuscule
        assert_eq!(sorted(&["école", "Ecole", "ecole"]), ["ecole", "Ecole", "école"]);
        assert!(sort_key("Rapport Été").contains(&sort_key("ete")));
    }

    /// Comme GNOME Fichiers : ponctuation ignorée, point d'abord, nombres avant lettres
    #[test]
    fn comme_gnome() {
        assert_eq!(
            sorted(&["_Modeles", "@archives", "Lettre", "00. A traiter", "10. Livres", "2. Notes", "Banque"]),
            ["00. A traiter", "2. Notes", "10. Livres", "@archives", "Banque", "Lettre", "_Modeles"]
        );
        assert_eq!(sorted(&["rapport-2.pdf", "rapport.pdf", "rapport 1.pdf"]), ["rapport.pdf", "rapport 1.pdf", "rapport-2.pdf"]);
        assert_eq!(sorted(&["Projet final", "Projetfinal", "Projet-final"]), ["Projet final", "Projet-final", "Projetfinal"]);
        assert_eq!(sorted(&["a.txt", "a1", "ab"]), ["a.txt", "a1", "ab"]);
        assert_eq!(sorted(&["Œuvre", "oeuvre", "odeur"]), ["odeur", "oeuvre", "Œuvre"]);
        let long = "x".repeat(80);
        assert_eq!(compare(&format!("{long}a"), &format!("{long}b")), Ordering::Less);
    }
}
