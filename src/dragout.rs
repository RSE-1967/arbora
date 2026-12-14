//! Glisser des fichiers hors d'Arbora vers une autre application (Windows).
//!
//! egui et winit savent recevoir des fichiers déposés, mais pas en envoyer. Sous
//! Windows, quand un glisser-déposer commencé dans Arbora sort de la fenêtre, Arbora
//! passe la main au glisser-déposer du système (OLE, DoDragDrop) avec la crate `drag` :
//! le navigateur (SharePoint ou OneDrive en ligne), Outlook, Teams ou l'Explorateur
//! reçoivent les fichiers comme s'ils venaient de l'Explorateur. Les fichiers sont
//! toujours copiés, jamais déplacés.
//!
//! Sous Linux, winit ne le permet pas (la crate `drag` y demande une fenêtre GTK) :
//! `start` ne fait rien et le glisser-déposer reste interne à Arbora.
//!
//! Arbora — créé par Roberto Segalla (RSE).

use std::path::PathBuf;

/// Le glisser-déposer vers les autres applications est-il possible ici ?
pub fn supported() -> bool {
    cfg!(windows)
}

/// Lance le glisser-déposer du système avec ces fichiers. Bloquant jusqu'au dépôt ou
/// à l'abandon (Windows gère la souris pendant ce temps). Rend vrai si les fichiers
/// ont été déposés quelque part.
#[cfg(windows)]
pub fn start(frame: &eframe::Frame, paths: &[PathBuf]) -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    // Chemins absolus uniquement, et seulement ceux qui existent encore
    let files: Vec<PathBuf> = paths.iter().filter(|p| p.is_absolute() && p.exists()).cloned().collect();
    if files.is_empty() {
        return false;
    }
    // Image sous le pointeur : l'icône d'Arbora en 64 pixels (Windows ajoute le nombre
    // de fichiers et « Copier »)
    let image = drag::Image::Raw(crate::desktop::ICON_PNGS[3].1.to_vec());
    let dropped = Arc::new(AtomicBool::new(false));
    let flag = dropped.clone();
    let options = drag::Options { mode: drag::DragMode::Copy, ..Default::default() };
    let r = drag::start_drag(
        frame,
        drag::DragItem::Files(files),
        image,
        move |result, _pos| {
            flag.store(matches!(result, drag::DragResult::Dropped), Ordering::Relaxed);
        },
        options,
    );
    r.is_ok() && dropped.load(Ordering::Relaxed)
}

#[cfg(not(windows))]
pub fn start(_frame: &eframe::Frame, _paths: &[PathBuf]) -> bool {
    false
}
