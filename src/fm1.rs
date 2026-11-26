//! Service D-Bus org.freedesktop.FileManager1 (Linux).
//! Les navigateurs et d'autres applications l'appellent pour « Afficher dans le dossier ».

use std::sync::mpsc::{self, Receiver, Sender};

use eframe::egui;

use crate::app::FmCmd;
use crate::desktop::uri_to_path;

struct FileManager1 {
    tx: Sender<FmCmd>,
    ctx: egui::Context,
}

impl FileManager1 {
    fn send(&self, uris: Vec<String>, folder: bool) {
        for u in uris {
            if let Some(p) = uri_to_path(&u) {
                let cmd = if folder { FmCmd::ShowFolder(p) } else { FmCmd::ShowItem(p) };
                let _ = self.tx.send(cmd);
            }
        }
        self.ctx.request_repaint();
    }
}

#[zbus::interface(name = "org.freedesktop.FileManager1")]
impl FileManager1 {
    fn show_folders(&self, uris: Vec<String>, _startup_id: String) {
        self.send(uris, true);
    }

    fn show_items(&self, uris: Vec<String>, _startup_id: String) {
        self.send(uris, false);
    }

    fn show_item_properties(&self, uris: Vec<String>, _startup_id: String) {
        self.send(uris, false);
    }
}

/// Publie le service sur le bus de session. Si Nautilus l'occupe déjà, on s'en passe.
pub fn spawn(ctx: egui::Context) -> Receiver<FmCmd> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let service = FileManager1 { tx, ctx };
        let conn = zbus::blocking::connection::Builder::session()
            .and_then(|b| b.name("org.freedesktop.FileManager1"))
            .and_then(|b| b.serve_at("/org/freedesktop/FileManager1", service))
            .and_then(|b| b.build());
        if let Ok(conn) = conn {
            // La connexion doit rester ouverte tant que l'application tourne
            let _keep = conn;
            loop {
                std::thread::park();
            }
        }
    });
    rx
}
