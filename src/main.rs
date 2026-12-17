//! Point d'entrée : lit le dossier à ouvrir sur la ligne de commande, détecte le
//! système (GNOME, KDE, Windows, macOS), prépare la fenêtre puis lance l'interface
//! (`app::FileManager`). L'organisation du code est décrite dans docs/ARCHITECTURE.md.
//!
//! Arbora — gestionnaire de fichiers créé par Roberto Segalla (RSE).
//! Licence GPL-3.0 (fichier LICENSE). SPDX-License-Identifier: GPL-3.0-only

// Sous Windows, pas de fenêtre de console à côté de l'application
#![cfg_attr(windows, windows_subsystem = "windows")]

// Les macros t! et tf! (traductions) servent dans tous les modules : en premier
#[macro_use]
mod i18n;
mod app;
mod archive;
mod builtin_icons;
mod apps;
mod cloudsync;
mod create;
mod cryptomator;
mod desktop;
mod dialog;
mod dragout;
mod docthumb;
mod favorites;
#[cfg(target_os = "linux")]
mod fm1;
mod fs_ops;
mod gnome;
mod icons;
mod kinds;
mod legacy;
mod markdown;
mod natural;
mod network;
mod odf;
mod office;
mod office_parse;
mod ops;
mod preview;
mod settings;
mod sharepoint;
mod search;
mod sorting;
mod tags;
mod textenc;
mod theme;
mod thumbcache;
mod thumbs;
mod watch;
mod winassoc;

use eframe::egui;
use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    // « --version » : vérifier quelle version tourne (AppImage, .exe)
    if std::env::args().skip(1).any(|a| a == "--version" || a == "-V") {
        println!("Arbora {} — Roberto Segalla (RSE), GPL-3.0", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    // Anciens noms (« RSE-FS », « Fichiers ») : préférences, favoris, serveurs et
    // disques SharePoint repris tels quels
    desktop::migrate_old_name();
    #[cfg(target_os = "linux")]
    sharepoint::migrate_autostart();
    // Disques SharePoint sans fenêtre : montage à l'ouverture de session, démontage
    if std::env::args().any(|a| a == "--mount-sharepoint") {
        std::process::exit(sharepoint::mount_auto());
    }
    if std::env::args().any(|a| a == "--unmount-sharepoint") {
        std::process::exit(sharepoint::unmount_all());
    }
    // Argument : dossier ou fichier à afficher, chemin ou URI file:// (%U du .desktop).
    // Les options comme --service (lancement par D-Bus) sont ignorées ici.
    let target = std::env::args()
        .skip(1)
        .find(|a| !a.starts_with("--"))
        .and_then(|a| desktop::uri_to_path(&a));
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    // Préférences lues une fois ici : langue de l'interface, dossier de départ
    let st = settings::Settings::load(&app::settings_path());
    i18n::apply(&st.language);
    let (start, select) = match target {
        Some(p) if p.is_dir() => (p, None),
        Some(p) if p.exists() => (p.parent().map(|x| x.to_path_buf()).unwrap_or(home), Some(p)),
        _ => {
            // Préférence « Au démarrage : le dernier dossier »
            match st.last_folder.filter(|d| st.start_last && d.is_dir()) {
                Some(d) => (d, None),
                None => (home, None),
            }
        }
    };
    let desk = desktop::Desktop::detect();
    // Travaux de démarrage lancés tout de suite, en parallèle de la création de la
    // fenêtre (OpenGL) : polices, thème d'icônes, réglages du système
    theme::prefetch_fonts();
    theme::prefetch_system(desk);
    icons::prefetch(app::default_icon_theme(desk));
    // Raccourci et icône pour le dock de GNOME (en arrière-plan, sans retarder l'ouverture)
    // (pas dans un Flatpak : le paquet installe lui-même raccourci et icône).
    // Écrit AVANT la fenêtre : GNOME associe la fenêtre à son raccourci au moment où
    // elle apparaît ; un raccourci créé après lui laisserait l'icône générique. Les
    // fichiers ne sont réécrits que s'ils ont changé : quelques lectures, rien de plus.
    #[cfg(target_os = "linux")]
    if std::env::var_os("FLATPAK_ID").is_none() {
        let _ = desktop::ensure_desktop_entry();
        std::thread::spawn(desktop::migrate_dock_favorite);
    }
    // Sous GNOME, la barre de titre est dessinée par l'application, comme Nautilus
    let csd = cfg!(target_os = "linux") && matches!(desk, desktop::Desktop::Gnome | desktop::Desktop::OtherLinux);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1150.0, 720.0])
            .with_min_inner_size([720.0, 420.0])
            .with_title(app::APP_NAME)
            // Identifiant de la fenêtre = nom du raccourci .desktop : c'est ainsi que
            // GNOME trouve l'icône du dock. Dans un Flatpak, l'identifiant du paquet.
            .with_app_id(std::env::var("FLATPAK_ID").unwrap_or_else(|_| desktop::APP_ID.to_string()))
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../packaging/icons/arbora-256.png"))
                    .unwrap_or_default(),
            )
            .with_decorations(!csd)
            .with_transparent(csd),
        ..Default::default()
    };

    eframe::run_native(
        app::APP_NAME,
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            app::setup_style(&cc.egui_ctx);
            let glyphs = theme::install_system_fonts(&cc.egui_ctx, desk, None);
            #[cfg(target_os = "linux")]
            let fm_rx = Some(fm1::spawn(cc.egui_ctx.clone()));
            #[cfg(not(target_os = "linux"))]
            let fm_rx = None;
            Ok(Box::new(app::FileManager::new(start, select, &cc.egui_ctx, desk, glyphs, fm_rx, csd)))
        }),
    )
}
