//! Arbora — créé par Roberto Segalla (RSE).
//!
//! Étape de compilation : pour Windows, intègre l'icône de l'application dans le
//! fichier .exe (visible dans l'Explorateur, le menu Démarrer et la barre des tâches).
//! Pour Linux et macOS, rien à faire : l'icône vient du fichier .desktop ou du paquet.

fn main() {
    println!("cargo:rerun-if-changed=packaging/icons/arbora.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("packaging/icons/arbora.ico");
    res.set("FileDescription", "Arbora, gestionnaire de fichiers");
    res.set("ProductName", "Arbora");
    res.set("CompanyName", "Roberto Segalla (RSE)");
    res.set("LegalCopyright", "© 2026 Roberto Segalla (RSE), licence GPL-3.0");
    // Sans l'outil de ressources (windres), le programme se compile quand même, avec
    // une icône générique dans l'Explorateur
    if let Err(e) = res.compile() {
        println!("cargo:warning=icône non intégrée au .exe : {e}");
    }
}
