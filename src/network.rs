//! Réseau, avec l'outil `gio` de GNOME (aucune bibliothèque C liée à l'application).
//! Les partages montés par gvfs apparaissent comme des dossiers ordinaires dans
//! $XDG_RUNTIME_DIR/gvfs : ce sont les mêmes connexions que dans Nautilus.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Ordinateur ou partage visible sur le réseau
#[derive(Clone, Debug, PartialEq)]
pub struct NetItem {
    pub name: String,
    pub uri: String,
}

pub fn gvfs_root() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("gvfs"))
}

pub fn is_gvfs(path: &Path) -> bool {
    gvfs_root().map(|r| path.starts_with(r)).unwrap_or(false)
}

/// « smb-share:server=nas.local,share=cours » -> « cours sur nas.local »
pub fn mount_label(dir_name: &str) -> String {
    let (kind, params) = dir_name.split_once(':').unwrap_or(("", dir_name));
    let get = |k: &str| {
        params.split(',').find_map(|kv| {
            let (a, b) = kv.split_once('=')?;
            (a == k).then(|| b.to_string())
        })
    };
    let host = get("server").or_else(|| get("host")).unwrap_or_default();
    match (kind, get("share")) {
        (_, Some(share)) => tf!("{} sur {}", share, host),
        ("smb-server", None) => host,
        ("sftp", None) | ("ftp", None) | ("dav", None) | ("davs", None) => {
            match get("user") {
                Some(u) => format!("{u}@{host}"),
                None => host,
            }
        }
        _ if !host.is_empty() => host,
        _ => dir_name.to_string(),
    }
}

/// Partages déjà connectés (dossiers de gvfs)
pub fn mounted() -> Vec<(String, PathBuf)> {
    let Some(root) = gvfs_root() else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut v: Vec<(String, PathBuf)> = rd
        .flatten()
        .map(|e| (mount_label(&e.file_name().to_string_lossy()), e.path()))
        .collect();
    v.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    v
}

fn attr_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let k = format!("{key}=");
    let i = line.find(&k)? + k.len();
    let rest = &line[i..];
    // La valeur s'arrête à l'attribut suivant
    let end = rest.find(" standard::").or_else(|| rest.find("\tstandard::")).unwrap_or(rest.len());
    Some(rest[..end].trim())
}

/// Sortie de `gio list -l -a standard::display-name,standard::target-uri network:///`
pub fn parse_gio_list(text: &str) -> Vec<NetItem> {
    let mut v = Vec::new();
    for line in text.lines() {
        let Some(uri) = attr_value(line, "standard::target-uri") else { continue };
        let name = attr_value(line, "standard::display-name")
            .map(String::from)
            .unwrap_or_else(|| line.split('\t').next().unwrap_or("").to_string());
        if !uri.is_empty() {
            v.push(NetItem { name, uri: uri.to_string() });
        }
    }
    v
}

/// Ordinateurs découverts sur le réseau local (Samba, WebDAV, etc.)
pub fn discover() -> Vec<NetItem> {
    Command::new("gio")
        .args(["list", "-l", "-a", "standard::display-name,standard::target-uri", "network:///"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_gio_list(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

pub fn available() -> bool {
    // Sous Windows : partages SMB avec « net use », sans découverte automatique
    cfg!(windows) || (cfg!(target_os = "linux") && Command::new("gio").arg("version").output().map(|o| o.status.success()).unwrap_or(false))
}

/// Ligne « local path: /run/user/1000/gvfs/… » de `gio info`
pub fn parse_local_path(info: &str) -> Option<PathBuf> {
    info.lines()
        .find_map(|l| l.trim().strip_prefix("local path:"))
        .map(|p| PathBuf::from(p.trim()))
}

pub fn local_path(uri: &str) -> Option<PathBuf> {
    let out = Command::new("gio").args(["info", uri]).output().ok()?;
    parse_local_path(&String::from_utf8_lossy(&out.stdout))
}

/// Identifiants pour un partage protégé
#[derive(Clone, Debug, Default)]
pub struct Credentials {
    pub user: String,
    pub domain: String,
    pub password: String,
}

/// Monte une adresse (smb://, sftp://, ftp://, dav://…) et renvoie son dossier local.
/// Sans identifiants : connexion anonyme. Bloquant : à appeler hors de l'interface.
pub fn mount(uri: &str, cred: Option<&Credentials>) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        mount_windows(uri, cred)
    }
    #[cfg(not(windows))]
    {
        mount_gio(uri, cred)
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn mount_gio(uri: &str, cred: Option<&Credentials>) -> Result<PathBuf, String> {
    if let Some(p) = local_path(uri).filter(|p| p.exists()) {
        return Ok(p);
    }
    let mut cmd = Command::new("gio");
    cmd.arg("mount");
    if cred.is_none() {
        cmd.arg("--anonymous");
    }
    cmd.arg(uri).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| tf!("gio introuvable : {}", e))?;
    if let (Some(c), Some(stdin)) = (cred, child.stdin.as_mut()) {
        // gio demande, selon le protocole : utilisateur, domaine, mot de passe
        let answers = if uri.starts_with("smb://") {
            format!("{}\n{}\n{}\n", c.user, c.domain, c.password)
        } else if uri.contains('@') {
            format!("{}\n", c.password)
        } else {
            format!("{}\n{}\n", c.user, c.password)
        };
        let _ = stdin.write_all(answers.as_bytes());
    }
    drop(child.stdin.take());
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { t!("connexion refusée").into() } else { err });
    }
    local_path(uri).ok_or_else(|| t!("partage monté, mais dossier local introuvable").to_string())
}

pub fn unmount(path: &Path) -> Result<(), String> {
    if cfg!(windows) {
        let out = Command::new("net").arg("use").arg(path).args(["/delete", "/y"]).output().map_err(|e| e.to_string())?;
        return if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) };
    }
    let out = Command::new("gio")
        .args(["mount", "-u"])
        .arg(path)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// L'erreur demande-t-elle un mot de passe ?
pub fn needs_password(err: &str) -> bool {
    let e = err.to_lowercase();
    ["password", "mot de passe", "authentication", "authentification", "permission denied", "anonymous", "anonyme", "access denied", "accès refusé"]
        .iter()
        .any(|k| e.contains(k))
}

// ===========================================================================
// Protocoles et serveurs enregistrés
// ===========================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Protocol {
    #[default]
    Smb,
    Sftp,
    Ftp,
    Ftps,
    WebDav,
    WebDavs,
    Nfs,
    Afp,
}

impl Protocol {
    pub const ALL: [Protocol; 8] =
        [Protocol::Smb, Protocol::Sftp, Protocol::Ftp, Protocol::Ftps, Protocol::WebDav, Protocol::WebDavs, Protocol::Nfs, Protocol::Afp];

    pub fn label(self) -> &'static str {
        match self {
            Protocol::Smb => t!("Partage Windows (SMB)"),
            Protocol::Sftp => "SSH (SFTP)",
            Protocol::Ftp => "FTP",
            Protocol::Ftps => t!("FTP sécurisé (FTPS)"),
            Protocol::WebDav => "WebDAV",
            Protocol::WebDavs => t!("WebDAV sécurisé (HTTPS)"),
            Protocol::Nfs => "NFS",
            Protocol::Afp => "Apple (AFP)",
        }
    }

    pub fn scheme(self) -> &'static str {
        match self {
            Protocol::Smb => "smb",
            Protocol::Sftp => "sftp",
            Protocol::Ftp => "ftp",
            Protocol::Ftps => "ftps",
            Protocol::WebDav => "dav",
            Protocol::WebDavs => "davs",
            Protocol::Nfs => "nfs",
            Protocol::Afp => "afp",
        }
    }

    pub fn from_scheme(s: &str) -> Option<Protocol> {
        Some(match s.to_lowercase().as_str() {
            "smb" | "cifs" => Protocol::Smb,
            "sftp" | "ssh" => Protocol::Sftp,
            "ftp" => Protocol::Ftp,
            "ftps" => Protocol::Ftps,
            "dav" | "webdav" | "http" => Protocol::WebDav,
            "davs" | "webdavs" | "https" => Protocol::WebDavs,
            "nfs" => Protocol::Nfs,
            "afp" => Protocol::Afp,
            _ => return None,
        })
    }

    pub fn default_port(self) -> u16 {
        match self {
            Protocol::Smb => 445,
            Protocol::Sftp => 22,
            Protocol::Ftp => 21,
            Protocol::Ftps => 990,
            Protocol::WebDav => 80,
            Protocol::WebDavs => 443,
            Protocol::Nfs => 2049,
            Protocol::Afp => 548,
        }
    }

    /// Texte d'aide du champ « dossier »
    pub fn path_hint(self) -> &'static str {
        match self {
            Protocol::Smb => t!("partage, par ex. cours"),
            Protocol::Nfs => t!("export, par ex. /srv/partage"),
            Protocol::WebDav | Protocol::WebDavs => t!("chemin, par ex. remote.php/dav/files/marc"),
            _ => t!("dossier, par ex. /home/marc"),
        }
    }

    pub fn has_domain(self) -> bool {
        self == Protocol::Smb
    }

    /// Le protocole fonctionne-t-il sur ce système ?
    pub fn supported(self) -> bool {
        if cfg!(windows) {
            self == Protocol::Smb
        } else {
            cfg!(target_os = "linux")
        }
    }
}

/// Serveur enregistré : tout sauf le mot de passe (gardé dans le trousseau)
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Server {
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub user: String,
    pub domain: String,
}

/// Encodage des caractères réservés dans une adresse (« @ » d'un identifiant…)
fn enc(s: &str, keep_slash: bool) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        let ok = b.is_ascii_alphanumeric() || b"-._~".contains(&b) || (keep_slash && b == b'/');
        if ok {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn dec(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Server {
    /// Adresse pour gio. Pour SMB, l'utilisateur et le domaine ne sont pas dans
    /// l'adresse : gio les demande, et `mount` les lui donne.
    pub fn uri(&self) -> String {
        let host = self.host.trim();
        let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
        let auth = if self.protocol != Protocol::Smb && !self.user.trim().is_empty() {
            format!("{}@", enc(self.user.trim(), false))
        } else {
            String::new()
        };
        let port = self.port.filter(|p| *p != self.protocol.default_port()).map(|p| format!(":{p}")).unwrap_or_default();
        let path = enc(self.path.trim().trim_start_matches('/'), true);
        format!("{}://{auth}{host}{port}/{path}", self.protocol.scheme())
    }

    /// Serveur décrit par une adresse saisie (« sftp://marc@serveur:2222/home »)
    pub fn from_uri(uri: &str) -> Option<Server> {
        let (scheme, rest) = uri.trim().split_once("://").unwrap_or(("smb", uri.trim()));
        let protocol = Protocol::from_scheme(scheme)?;
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (user, hostport) = match authority.rsplit_once('@') {
            Some((u, h)) => (dec(u), h),
            None => (String::new(), authority),
        };
        let (domain, user) = match user.split_once(';') {
            Some((d, u)) => (d.to_string(), u.to_string()),
            None => (String::new(), user),
        };
        let (host, port) = if let Some(h) = hostport.strip_prefix('[') {
            let (h, p) = h.split_once(']').unwrap_or((h, ""));
            (h.to_string(), p.strip_prefix(':').and_then(|p| p.parse().ok()))
        } else {
            match hostport.rsplit_once(':') {
                Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse().ok()),
                _ => (hostport.to_string(), None),
            }
        };
        if host.is_empty() {
            return None;
        }
        Some(Server { name: String::new(), protocol, host, port, path: dec(path.trim_end_matches('/')), user, domain })
    }

    /// Nom affiché : celui choisi, sinon « partage sur serveur »
    pub fn display(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        let path = self.path.trim_matches('/');
        if path.is_empty() {
            self.host.clone()
        } else {
            tf!("{} sur {}", path.rsplit('/').next().unwrap_or(path), self.host)
        }
    }
}

/// Fichier des serveurs : une ligne par serveur, champs séparés par des tabulations
/// (nom, adresse, utilisateur, domaine)
pub fn parse_servers(text: &str) -> Vec<Server> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let mut s = Server::from_uri(f.get(1)?)?;
            s.name = f.first().unwrap_or(&"").to_string();
            if let Some(u) = f.get(2).filter(|u| !u.is_empty()) {
                s.user = u.to_string();
            }
            s.domain = f.get(3).unwrap_or(&"").to_string();
            Some(s)
        })
        .collect()
}

pub fn servers_text(list: &[Server]) -> String {
    let clean = |s: &str| s.replace(['\t', '\n'], " ");
    let mut out = String::from("# Serveurs enregistrés par Arbora : nom, adresse, utilisateur, domaine\n");
    for s in list {
        out.push_str(&format!("{}\t{}\t{}\t{}\n", clean(&s.name), s.uri(), clean(&s.user), clean(&s.domain)));
    }
    out
}

// --- Trousseau (GNOME Keyring, KWallet…) par l'outil secret-tool ---

pub fn keyring_available() -> bool {
    cfg!(target_os = "linux") && Command::new("secret-tool").arg("--version").output().is_ok()
}

fn secret_attrs(uri: &str, user: &str) -> [String; 6] {
    // « fichiers » : nom d'origine, gardé pour retrouver les mots de passe déjà enregistrés
    ["application".into(), "fichiers".into(), "serveur".into(), uri.to_string(), "utilisateur".into(), user.to_string()]
}

/// Enregistre le mot de passe dans le trousseau du système (jamais dans un fichier)
pub fn store_password(uri: &str, user: &str, password: &str) -> Result<(), String> {
    let mut child = Command::new("secret-tool")
        .args(["store", "--label", &format!("Arbora : {uri}")])
        .args(secret_attrs(uri, user))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(password.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn lookup_password(uri: &str, user: &str) -> Option<String> {
    let out = Command::new("secret-tool").arg("lookup").args(secret_attrs(uri, user)).output().ok()?;
    let pw = String::from_utf8(out.stdout).ok()?;
    (out.status.success() && !pw.is_empty()).then_some(pw)
}

pub fn forget_password(uri: &str, user: &str) {
    let _ = Command::new("secret-tool").arg("clear").args(secret_attrs(uri, user)).status();
}

/// Windows : partage SMB monté avec « net use », puis ouvert par son chemin UNC
#[cfg(windows)]
fn mount_windows(uri: &str, cred: Option<&Credentials>) -> Result<PathBuf, String> {
    let s = Server::from_uri(uri).ok_or(t!("adresse invalide"))?;
    if s.protocol != Protocol::Smb {
        return Err(t!("sous Windows, seuls les partages Windows (SMB) sont pris en charge").into());
    }
    let mut unc = format!(r"\\{}", s.host);
    let share = s.path.trim_matches('/');
    if !share.is_empty() {
        unc.push('\\');
        unc.push_str(&share.replace('/', "\\"));
    }
    // « net use » demande un partage : \\serveur\partage
    let root: String = unc.split('\\').take(4).collect::<Vec<_>>().join("\\");
    let mut cmd = Command::new("net");
    cmd.arg("use").arg(&root);
    if let Some(c) = cred {
        cmd.arg(&c.password);
        let user = if c.domain.is_empty() || c.domain == "WORKGROUP" { c.user.clone() } else { format!("{}\\{}", c.domain, c.user) };
        cmd.arg(format!("/user:{user}"));
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    let p = PathBuf::from(&unc);
    if out.status.success() || p.exists() {
        Ok(p)
    } else {
        let e = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if e.is_empty() { t!("connexion refusée (mot de passe ?)").into() } else { e })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adresses_des_protocoles() {
        let s = Server { protocol: Protocol::Sftp, host: "serveur.ch".into(), port: Some(2222), path: "/home/marc".into(), user: "marc@ecole".into(), ..Default::default() };
        assert_eq!(s.uri(), "sftp://marc%40ecole@serveur.ch:2222/home/marc");
        let back = Server::from_uri(&s.uri()).unwrap();
        assert_eq!((back.user.as_str(), back.port, back.path.as_str()), ("marc@ecole", Some(2222), "home/marc"));
        // Port par défaut omis ; SMB sans utilisateur dans l'adresse
        let s = Server { protocol: Protocol::Smb, host: "nas.local".into(), port: Some(445), path: "Cours 2026".into(), user: "rse".into(), domain: "ECOLE".into(), ..Default::default() };
        assert_eq!(s.uri(), "smb://nas.local/Cours%202026");
        assert_eq!(s.display(), "Cours 2026 sur nas.local");
        let s = Server { protocol: Protocol::WebDavs, host: "cloud.ch".into(), path: "remote.php/dav".into(), ..Default::default() };
        assert_eq!(s.uri(), "davs://cloud.ch/remote.php/dav");
        let v6 = Server::from_uri("ftp://[fe80::1]:2121/pub").unwrap();
        assert_eq!((v6.host.as_str(), v6.port), ("fe80::1", Some(2121)));
        assert_eq!(v6.uri(), "ftp://[fe80::1]:2121/pub");
        let d = Server::from_uri("smb://ECOLE;rse@nas/cours").unwrap();
        assert_eq!((d.domain.as_str(), d.user.as_str()), ("ECOLE", "rse"));
        assert_eq!(Server::from_uri("ssh://pc").unwrap().protocol, Protocol::Sftp);
        assert!(Server::from_uri("gopher://x").is_none());
    }

    #[test]
    fn fichier_des_serveurs() {
        let list = vec![
            Server { name: "NAS école".into(), protocol: Protocol::Smb, host: "nas".into(), path: "cours".into(), user: "rse".into(), domain: "ECOLE".into(), ..Default::default() },
            Server { protocol: Protocol::Sftp, host: "pc".into(), user: "marc".into(), ..Default::default() },
        ];
        assert_eq!(parse_servers(&servers_text(&list)), list);
    }

    #[test]
    fn etiquettes() {
        assert_eq!(mount_label("smb-share:server=nas.local,share=cours"), "cours sur nas.local");
        assert_eq!(mount_label("sftp:host=serveur.ch,user=marc"), "marc@serveur.ch");
        assert_eq!(mount_label("smb-server:server=nas"), "nas");
        assert_eq!(mount_label("bizarre"), "bizarre");
    }

    #[test]
    fn liste_gio() {
        let t = "smb-root\t0\t(shortcut) standard::display-name=Réseau Windows standard::target-uri=smb:///\n\
                 nas.local\t0\t(shortcut) standard::display-name=NAS de l'école standard::target-uri=smb://nas.local/\n\
                 autre\t0\t(directory)\n";
        let v = parse_gio_list(t);
        assert_eq!(v.len(), 2);
        assert_eq!(v[1], NetItem { name: "NAS de l'école".into(), uri: "smb://nas.local/".into() });
    }

    #[test]
    fn chemin_local() {
        let info = "display name: cours sur nas\nuri: smb://nas/cours/\nlocal path: /run/user/1000/gvfs/smb-share:server=nas,share=cours\n";
        assert_eq!(
            parse_local_path(info),
            Some(PathBuf::from("/run/user/1000/gvfs/smb-share:server=nas,share=cours"))
        );
        assert!(needs_password("gio: smb://nas/x: Failed to mount Windows share: Permission denied"));
        assert!(!needs_password("No such file or directory"));
    }
}
