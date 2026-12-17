//! Dossiers synchronisés de Windows (kDrive, OneDrive, Nextcloud, Dropbox…), tels
//! que l'Explorateur les montre dans son volet de navigation.
//!
//! Windows en garde la liste à deux endroits du registre :
//! - les racines de synchronisation des fichiers à la demande (« Lite Sync » de
//!   kDrive, OneDrive) : `HKLM\…\Explorer\SyncRootManager\<fournisseur>\UserSyncRoots` ;
//! - les entrées épinglées dans le volet : `HKCU\…\Explorer\Desktop\NameSpace\{CLSID}`,
//!   dont le dossier est la valeur `TargetFolderPath` de
//!   `HKCU\Software\Classes\CLSID\{CLSID}\Instance\InitPropertyBag`.
//!
//! La lecture passe par `reg query` (trois appels, environ 100 ms) : elle se fait
//! dans le fil qui prépare le panneau latéral, jamais pendant l'affichage.

use std::path::PathBuf;

use crate::winassoc::parse_reg_tree;

#[cfg_attr(not(windows), allow(dead_code))]
const NAMESPACE: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Desktop\\NameSpace";
#[cfg_attr(not(windows), allow(dead_code))]
const CLSID: &str = "HKCU\\Software\\Classes\\CLSID";
#[cfg_attr(not(windows), allow(dead_code))]
const SYNC_ROOTS: &str = "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SyncRootManager";

/// Dossiers trouvés dans les sorties de `reg query` : (nom affiché, chemin brut,
/// variables d'environnement pas encore remplacées). Sans doublon de chemin.
/// - `namespace` : `reg query <NAMESPACE> /s`
/// - `clsid` : `reg query <CLSID> /s /f TargetFolderPath /e`
/// - `sync_roots` : `reg query <SYNC_ROOTS> /s`
pub fn parse(namespace: &str, clsid: &str, sync_roots: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    let mut push = |label: String, path: String| {
        let path = path.trim().trim_end_matches('\\').to_string();
        if path.is_empty() || v.iter().any(|(_, p)| p.eq_ignore_ascii_case(&path)) {
            return;
        }
        let label = if label.trim().is_empty() { folder_name(&path) } else { label.trim().to_string() };
        v.push((label, path));
    };

    // Volet de navigation : {CLSID} → nom affiché
    let names: Vec<(String, String)> = parse_reg_tree(namespace)
        .into_iter()
        .filter_map(|(key, vals)| {
            let id = clsid_of(&key)?;
            let name = vals.iter().find(|(n, _)| n.is_empty()).map(|(_, d)| d.clone()).unwrap_or_default();
            Some((id, name))
        })
        .collect();
    for (key, vals) in parse_reg_tree(clsid) {
        if !key.to_lowercase().ends_with("\\instance\\initpropertybag") {
            continue;
        }
        let Some(id) = clsid_of(&key) else { continue };
        // Seulement les entrées épinglées dans le volet (pas les autres extensions)
        let Some((_, name)) = names.iter().find(|(n, _)| n.eq_ignore_ascii_case(&id)) else { continue };
        if let Some((_, path)) = vals.iter().find(|(n, _)| n.eq_ignore_ascii_case("TargetFolderPath")) {
            push(name.clone(), path.clone());
        }
    }

    // Racines de synchronisation : nom du fournisseur, puis dossier par utilisateur
    let mut provider = String::new();
    for (key, vals) in parse_reg_tree(sync_roots) {
        let lower = key.to_lowercase();
        if lower.ends_with("\\usersyncroots") {
            for (_, path) in vals {
                push(provider.clone(), path);
            }
        } else if let Some(rest) = lower.split("\\syncrootmanager\\").nth(1) {
            if !rest.contains('\\') {
                // « kDrive!S-1-5-…!compte » : le nom affiché s'il est lisible,
                // sinon (ressource « @… ») le nom du dossier
                provider = vals
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("DisplayNameResource"))
                    .map(|(_, d)| d.clone())
                    .filter(|d| !d.starts_with('@'))
                    .unwrap_or_default();
            }
        }
    }
    v
}

/// {CLSID} contenu dans un chemin de clé
fn clsid_of(key: &str) -> Option<String> {
    key.split('\\').find(|p| p.starts_with('{') && p.ends_with('}')).map(str::to_string)
}

fn folder_name(path: &str) -> String {
    path.rsplit(['\\', '/']).find(|s| !s.is_empty()).unwrap_or(path).to_string()
}

/// Dossiers synchronisés existants, avec les variables (%USERPROFILE%…) remplacées
#[cfg(windows)]
pub fn folders() -> Vec<(String, PathBuf)> {
    let ns = reg(&[NAMESPACE, "/s"]);
    let cl = reg(&[CLSID, "/s", "/f", "TargetFolderPath", "/e"]);
    let sr = reg(&[SYNC_ROOTS, "/s"]);
    let mut v: Vec<(String, PathBuf)> = Vec::new();
    for (label, p) in parse(&ns, &cl, &sr) {
        let p = PathBuf::from(crate::winassoc::expand_env(&p, |k| std::env::var(k).ok()));
        // Les dossiers des autres comptes de l'ordinateur ne sont pas accessibles ;
        // le même dossier peut venir des deux listes, écrit autrement
        let same = |q: &PathBuf| q.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy());
        if p.is_dir() && !v.iter().any(|(_, q)| same(q)) {
            v.push((label, p));
        }
    }
    v
}

#[cfg(not(windows))]
pub fn folders() -> Vec<(String, PathBuf)> {
    Vec::new()
}

#[cfg(windows)]
fn reg(args: &[&str]) -> String {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("reg")
        .arg("query")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| crate::winassoc::console_text(&o.stdout))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NS: &str = "\r
HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Desktop\\NameSpace\\{AAAA-1111}\r
    (Default)    REG_SZ    kDrive\r
\r
HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Desktop\\NameSpace\\{BBBB-2222}\r
    (par défaut)    REG_SZ    Dropbox\r
";

    const CL: &str = "\r
HKEY_CURRENT_USER\\Software\\Classes\\CLSID\\{AAAA-1111}\\Instance\\InitPropertyBag\r
    TargetFolderPath    REG_EXPAND_SZ    %USERPROFILE%\\kDrive\r
\r
HKEY_CURRENT_USER\\Software\\Classes\\CLSID\\{CCCC-3333}\\Instance\\InitPropertyBag\r
    TargetFolderPath    REG_SZ    C:\\PasEpingle\r
\r
Fin de la recherche : 2 correspondance(s) trouvée(s).\r
";

    const SR: &str = "\r
HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SyncRootManager\\OneDrive!S-1-5-21-1!Personal\r
    DisplayNameResource    REG_SZ    @C:\\Program Files\\OneDrive\\res.dll,-128\r
    Flags    REG_DWORD    0x22\r
\r
HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SyncRootManager\\OneDrive!S-1-5-21-1!Personal\\UserSyncRoots\r
    S-1-5-21-1    REG_SZ    C:\\Users\\Eleve\\OneDrive\r
\r
HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SyncRootManager\\kDrive!S-1-5-21-1!42\r
    DisplayNameResource    REG_SZ    kDrive Ecole\r
\r
HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SyncRootManager\\kDrive!S-1-5-21-1!42\\UserSyncRoots\r
    S-1-5-21-1    REG_SZ    D:\\kDrive Ecole\\\r
\r
HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SyncRootManager\\kDrive!S-1-5-21-1!43\r
    DisplayNameResource    REG_SZ    kDrive\r
\r
HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Explorer\\SyncRootManager\\kDrive!S-1-5-21-1!43\\UserSyncRoots\r
    S-1-5-21-1    REG_SZ    %USERPROFILE%\\KDRIVE\r
";

    #[test]
    fn dossiers_synchronises() {
        let v = parse(NS, CL, SR);
        assert_eq!(
            v,
            vec![
                // Volet de navigation (épinglé), variable gardée pour plus tard
                ("kDrive".to_string(), "%USERPROFILE%\\kDrive".to_string()),
                // Nom illisible (« @… ») : nom du dossier
                ("OneDrive".to_string(), "C:\\Users\\Eleve\\OneDrive".to_string()),
                // Barre oblique finale enlevée, nom du fournisseur gardé
                ("kDrive Ecole".to_string(), "D:\\kDrive Ecole".to_string()),
            ]
        );
        // {CCCC-3333} n'est pas épinglé ; %USERPROFILE%\KDRIVE est un doublon (casse)
    }

    #[test]
    fn sorties_vides() {
        assert!(parse("", "", "").is_empty());
        assert_eq!(folder_name("C:\\Users\\x\\kDrive\\"), "kDrive");
        assert_eq!(clsid_of("HKEY\\a\\{X}\\b").as_deref(), Some("{X}"));
    }
}
