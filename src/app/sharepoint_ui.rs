//! Disques SharePoint dans RSE-FS : fenêtre d'ajout et de modification, menus,
//! montage et démontage en arrière-plan. Le travail avec rclone est dans
//! `crate::sharepoint` ; ici, seulement l'interface et le suivi des fils.
//!
//! RSE-FS — créé par Roberto Segalla (RSE).

use super::*;
use crate::sharepoint::{self, Drive, SetupEvent};
use std::sync::{Arc, Mutex};

/// Fin d'un montage ou d'un démontage lancé en arrière-plan
pub(super) enum SpDone {
    Mounted { name: String, result: Result<PathBuf, String>, open: bool },
    Unmounted { name: String, result: Result<(), String>, delete: bool },
}

/// Fenêtre « Ajouter / Modifier un disque SharePoint »
pub(super) struct SpDialog {
    /// Nom du disque modifié (None : nouveau disque)
    editing: Option<String>,
    name: String,
    site: String,
    folder: String,
    /// Le dossier suit le nom tant qu'on ne l'a pas changé à la main
    folder_auto: bool,
    subpath: String,
    read_only: bool,
    auto_mount: bool,
    client_id: String,
    client_secret: String,
    tenant: String,
    focus: bool,
    error: Option<String>,
    /// Connexion à Microsoft 365 en cours
    work: Option<SpWork>,
}

struct SpWork {
    rx: Receiver<SetupEvent>,
    pid: sharepoint::ChildPid,
    log: Vec<String>,
    link: Option<String>,
    ask: Option<SpAsk>,
    drive: Drive,
}

/// Question de rclone : quelle bibliothèque de documents monter
struct SpAsk {
    title: String,
    options: Vec<(String, String)>,
    choice: usize,
    reply: mpsc::Sender<Option<String>>,
}

/// « /home/prof/SharePoint/Cours » -> « ~/SharePoint/Cours »
fn short_home(p: &Path) -> String {
    match dirs::home_dir().and_then(|h| p.strip_prefix(&h).ok().map(|r| r.to_path_buf())) {
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

impl SpDialog {
    pub(super) fn new() -> Self {
        SpDialog {
            editing: None,
            name: String::new(),
            site: String::new(),
            folder: String::new(),
            folder_auto: true,
            subpath: String::new(),
            read_only: false,
            auto_mount: false,
            client_id: String::new(),
            client_secret: String::new(),
            tenant: String::new(),
            focus: true,
            error: None,
            work: None,
        }
    }

    pub(super) fn edit(d: &Drive) -> Self {
        SpDialog {
            editing: Some(d.name.clone()),
            name: d.name.clone(),
            site: d.site_url.clone(),
            folder: short_home(&d.mount_point),
            folder_auto: false,
            subpath: d.subpath.clone(),
            read_only: d.read_only,
            auto_mount: d.auto_mount,
            ..SpDialog::new()
        }
    }
}

/// Menu d'un disque SharePoint dans la vue Réseau
pub(super) fn drive_menu(ui: &mut egui::Ui, d: &Drive, mounted: bool, actions: &mut Vec<Action>) {
    menu_style(ui);
    if mitem(ui, t!("Ouvrir"), t!("Entrée"), true) {
        actions.push(Action::SpMount(d.name.clone()));
    }
    if mounted {
        if mitem(ui, t!("Ouvrir dans un nouvel onglet"), "", true) {
            actions.push(Action::NewTab(d.mount_point.clone()));
        }
        if mitem(ui, t!("Démonter"), "", true) {
            actions.push(Action::SpUnmount(d.name.clone()));
        }
    }
    msep(ui);
    if mitem(ui, t!("Modifier…"), "", true) {
        actions.push(Action::SpEdit(d.name.clone()));
    }
    if mitem(ui, t!("Monter à l'ouverture de session"), if d.auto_mount { "✓" } else { "" }, true) {
        actions.push(Action::SpAuto(d.name.clone()));
    }
    msep(ui);
    if mitem(ui, t!("Supprimer le disque…"), "", true) {
        actions.push(Action::SpDelete(d.name.clone()));
    }
}

impl FileManager {
    fn sp_find(&self, name: &str) -> Option<Drive> {
        self.sp_drives.iter().find(|d| d.name == name).cloned()
    }

    /// Disque à monter avant d'ouvrir `p` : l'élément « sharepoint://nom » de la vue
    /// Réseau, ou le dossier d'un disque qui n'est pas monté (barre latérale)
    pub(super) fn sp_target(&self, p: &Path) -> Option<Drive> {
        if self.sp_drives.is_empty() {
            return None;
        }
        if let Some(name) = p.to_str().and_then(|s| s.strip_prefix(sharepoint::SCHEME)) {
            return self.sp_find(name);
        }
        let d = self.sp_drives.iter().find(|d| d.mount_point == p)?;
        (!sharepoint::is_mounted(&d.mount_point)).then(|| d.clone())
    }

    fn sp_save(&mut self) {
        if let Err(e) = sharepoint::save(&self.sp_drives) {
            self.error(tf!("Disques SharePoint non enregistrés : {}", e));
        }
        self.side_dirty = true;
        if self.current == network_path() {
            self.reload();
        }
    }

    /// Monte en arrière-plan ; `open` : ouvre le disque quand il est prêt
    pub(super) fn sp_mount(&mut self, d: Drive, open: bool) {
        if sharepoint::is_mounted(&d.mount_point) {
            if open {
                self.navigate(d.mount_point);
            }
            return;
        }
        if !self.sp_busy.insert(d.name.clone()) {
            return;
        }
        self.info(tf!("Montage de « {} »…", d.name));
        let (tx, ctx) = (self.sp_tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = sharepoint::mount(&d).map(|_| d.mount_point.clone());
            let _ = tx.send(SpDone::Mounted { name: d.name, result, open });
            ctx.request_repaint();
        });
    }

    /// Démonte en arrière-plan ; `delete` : retire ensuite le disque et sa connexion
    pub(super) fn sp_unmount(&mut self, name: &str, force: bool, delete: bool) {
        let Some(d) = self.sp_find(name) else { return };
        if !self.sp_busy.insert(d.name.clone()) {
            return;
        }
        if self.current.starts_with(&d.mount_point) {
            self.navigate(network_path());
        }
        let (tx, ctx) = (self.sp_tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let mut result = if sharepoint::is_mounted(&d.mount_point) { sharepoint::unmount(&d.mount_point, force) } else { Ok(()) };
            if delete && result.is_ok() {
                // La connexion d'abord ; le dossier seulement s'il est resté vide
                result = sharepoint::delete_remote(&d.remote);
                let _ = std::fs::remove_dir(&d.mount_point);
            }
            let _ = tx.send(SpDone::Unmounted { name: d.name, result, delete });
            ctx.request_repaint();
        });
    }

    pub(super) fn sp_toggle_auto(&mut self, name: &str) {
        if let Some(d) = self.sp_drives.iter_mut().find(|d| d.name == name) {
            d.auto_mount = !d.auto_mount;
            let on = d.auto_mount;
            self.sp_save();
            self.info(if on {
                tf!("« {} » sera monté à l'ouverture de session", name)
            } else {
                tf!("« {} » ne sera plus monté à l'ouverture de session", name)
            });
        }
    }

    /// Résultats des montages et démontages
    pub(super) fn sp_poll(&mut self) {
        while let Ok(done) = self.sp_rx.try_recv() {
            match done {
                SpDone::Mounted { name, result, open } => {
                    self.sp_busy.remove(&name);
                    self.side_dirty = true;
                    match result {
                        Ok(mp) if open => self.navigate(mp),
                        Ok(_) if self.current == network_path() => self.reload(),
                        Ok(_) => {}
                        Err(e) => self.error(tf!("SharePoint « {} » : {}", name, e)),
                    }
                }
                SpDone::Unmounted { name, result, delete } => {
                    self.sp_busy.remove(&name);
                    match result {
                        Ok(()) if delete => {
                            self.sp_drives.retain(|d| d.name != name);
                            self.sp_save();
                            self.info(tf!("Disque « {} » supprimé", name));
                        }
                        Ok(()) => {
                            self.side_dirty = true;
                            if self.current == network_path() {
                                self.reload();
                            }
                            self.info(tf!("Disque « {} » démonté", name));
                        }
                        // Fichiers encore ouverts : on propose de forcer
                        Err(e) => self.sp_force = Some((name, e, delete)),
                    }
                }
            }
        }
    }

    /// Fenêtres SharePoint : ajout ou modification, suppression, démontage forcé
    pub(super) fn sharepoint_ui(&mut self, ctx: &egui::Context) {
        if let Some(name) = self.sp_delete.take() {
            let heading = tf!("Supprimer le disque « {} » ?", name);
            match dialog::alert(
                ctx,
                &self.palette,
                &dialog::Alert {
                    id: "sp_supprimer",
                    heading: &heading,
                    body: t!("Le disque est démonté et sa connexion retirée de cet ordinateur. Les fichiers restent sur SharePoint."),
                    buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Supprimer"), dialog::Look::Destructive)],
                    cancel: 0,
                    default: None,
                },
                |_| {},
            ) {
                Some(1) => self.sp_unmount(&name, false, true),
                Some(_) => {}
                None => self.sp_delete = Some(name),
            }
            return;
        }
        if let Some((name, err, delete)) = self.sp_force.take() {
            let heading = tf!("Démontage de « {} » impossible", name);
            match dialog::alert(
                ctx,
                &self.palette,
                &dialog::Alert {
                    id: "sp_forcer",
                    heading: &heading,
                    body: &err,
                    buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Forcer le démontage"), dialog::Look::Destructive)],
                    cancel: 0,
                    default: None,
                },
                |ui| {
                    ui.label(RichText::new(t!("Un document encore ouvert sur ce disque ne pourra plus être enregistré.")).small().weak());
                },
            ) {
                Some(1) => self.sp_unmount(&name, true, delete),
                Some(_) => {}
                None => self.sp_force = Some((name, err, delete)),
            }
            return;
        }
        self.sp_dialog_ui(ctx);
    }

    fn sp_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.sp_dialog.take() else { return };

        // Connexion en cours : messages de rclone
        let mut finished: Option<Result<(), String>> = None;
        if let Some(w) = d.work.as_mut() {
            while let Ok(ev) = w.rx.try_recv() {
                match ev {
                    SetupEvent::Log(s) => w.log.push(s),
                    SetupEvent::Link(u) => w.link = Some(u),
                    SetupEvent::Ask { title, options, reply } => w.ask = Some(SpAsk { title, options, choice: 0, reply }),
                    SetupEvent::Done(r) => finished = Some(r),
                }
            }
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        match finished {
            Some(Ok(())) => {
                if let Some(w) = d.work.take() {
                    self.sp_finish(d.editing.as_deref(), w.drive);
                }
                return;
            }
            Some(Err(e)) => {
                d.work = None;
                d.error = Some(e);
            }
            None => {}
        }

        let working = d.work.is_some();
        let asking = d.work.as_ref().is_some_and(|w| w.ask.is_some());
        let heading = if working {
            t!("Connexion à Microsoft 365")
        } else if d.editing.is_some() {
            t!("Modifier le disque SharePoint")
        } else {
            t!("Ajouter un disque SharePoint")
        };
        let ok_label = if d.editing.is_some() { t!("Enregistrer") } else { t!("Se connecter") };
        let form_buttons = [(t!("Annuler"), dialog::Look::Normal), (ok_label, dialog::Look::Suggested)];
        let ask_buttons = [(t!("Annuler"), dialog::Look::Normal), (t!("Continuer"), dialog::Look::Suggested)];
        let wait_buttons = [(t!("Annuler"), dialog::Look::Normal)];
        let buttons: &[(&str, dialog::Look)] = if asking {
            &ask_buttons
        } else if working {
            &wait_buttons
        } else {
            &form_buttons
        };
        let green = Color32::from_rgb(0x26, 0xa2, 0x69);
        let red = ctx.style().visuals.error_fg_color;

        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert { id: "sharepoint", heading, body: "", buttons, cancel: 0, default: if working && !asking { None } else { Some(1) } },
            |ui| {
                if let Some(w) = d.work.as_mut() {
                    sp_work_ui(ui, w);
                    return;
                }
                egui::Grid::new("sharepoint_champs").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label(t!("Nom"));
                    let r = ui.add(egui::TextEdit::singleline(&mut d.name).hint_text(t!("par ex. Cours élec")).desired_width(230.0));
                    if d.focus {
                        r.request_focus();
                        d.focus = false;
                    }
                    ui.end_row();
                    ui.label(t!("Adresse du site"));
                    ui.add(egui::TextEdit::singleline(&mut d.site).hint_text("https://ecole.sharepoint.com/sites/…").desired_width(230.0));
                    ui.end_row();
                    if !d.site.trim().is_empty() {
                        ui.label("");
                        match sharepoint::clean_site_url(&d.site) {
                            Some(u) => ui.label(RichText::new(tf!("Site utilisé : {}", u)).small().color(green)),
                            None => ui.label(RichText::new(t!("Adresse non reconnue (…sharepoint.com/sites/…)")).small().color(red)),
                        };
                        ui.end_row();
                    }
                    ui.label(t!("Dossier"));
                    if d.folder_auto {
                        d.folder = short_home(&sharepoint::default_mount_point(&d.name));
                    }
                    if ui.add(egui::TextEdit::singleline(&mut d.folder).desired_width(230.0)).changed() {
                        d.folder_auto = false;
                    }
                    ui.end_row();
                });
                ui.add_space(6.0);
                ui.checkbox(&mut d.read_only, t!("Lecture seule"));
                ui.checkbox(&mut d.auto_mount, t!("Monter à l'ouverture de session"));
                egui::CollapsingHeader::new(t!("Options avancées")).id_salt("sharepoint_avance").show(ui, |ui| {
                    egui::Grid::new("sharepoint_avance_champs").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                        ui.label(t!("Sous-dossier"));
                        ui.add(egui::TextEdit::singleline(&mut d.subpath).hint_text(t!("facultatif")).desired_width(200.0));
                        ui.end_row();
                        ui.label(t!("ID client"));
                        ui.add(egui::TextEdit::singleline(&mut d.client_id).desired_width(200.0));
                        ui.end_row();
                        ui.label(t!("Secret client"));
                        ui.add(egui::TextEdit::singleline(&mut d.client_secret).password(true).desired_width(200.0));
                        ui.end_row();
                        ui.label(t!("ID du tenant"));
                        ui.add(egui::TextEdit::singleline(&mut d.tenant).desired_width(200.0));
                        ui.end_row();
                    });
                    ui.label(
                        RichText::new(t!("Seulement si le service informatique vous a donné une application Azure (écoles qui bloquent rclone)."))
                            .small()
                            .weak(),
                    );
                });
                if !sharepoint::available() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(t!("rclone manque : dans un terminal, tapez « brew install rclone », puis rouvrez RSE-FS.")).small().color(red));
                }
                if let Some(e) = &d.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(e.as_str()).small().color(red));
                }
            },
        );

        match answer {
            // Annuler (ou Échap) : on arrête rclone s'il travaille
            Some(0) => {
                if let Some(w) = d.work.take() {
                    if let Some(a) = w.ask {
                        let _ = a.reply.send(None);
                    }
                    sharepoint::kill(&w.pid);
                }
            }
            Some(_) if asking => {
                if let Some(a) = d.work.as_mut().and_then(|w| w.ask.take()) {
                    let value = a.options.get(a.choice).map(|o| o.0.clone());
                    let _ = a.reply.send(value);
                }
                self.sp_dialog = Some(d);
            }
            Some(_) if !working => {
                self.sp_submit(d);
            }
            _ => self.sp_dialog = Some(d),
        }
    }

    /// « Se connecter » ou « Enregistrer » : vérifie le formulaire, puis enregistre
    /// tout de suite (modification sans changer de site) ou lance la connexion
    fn sp_submit(&mut self, mut d: SpDialog) {
        let name = sharepoint::clean_name(&d.name);
        let old = d.editing.as_deref().and_then(|n| self.sp_find(n));
        let site = sharepoint::clean_site_url(&d.site);
        let problem = if name.is_empty() {
            Some(t!("Donnez un nom au disque."))
        } else if self.sp_drives.iter().any(|x| x.name == name && Some(&x.name) != d.editing.as_ref()) {
            Some(t!("Un disque porte déjà ce nom."))
        } else if site.is_none() {
            Some(t!("Collez l'adresse d'un site SharePoint."))
        } else if !sharepoint::available() {
            Some(t!("rclone manque : dans un terminal, tapez « brew install rclone », puis rouvrez RSE-FS."))
        } else {
            None
        };
        if let Some(p) = problem {
            d.error = Some(p.to_string());
            self.sp_dialog = Some(d);
            return;
        }
        let site = site.unwrap_or_default();
        let folder = if d.folder.trim().is_empty() { sharepoint::default_mount_point(&name) } else { sharepoint::expand_home(&d.folder) };
        let mut drive = Drive {
            name: name.clone(),
            remote: String::new(),
            site_url: site.clone(),
            subpath: d.subpath.trim().to_string(),
            mount_point: folder,
            read_only: d.read_only,
            auto_mount: d.auto_mount,
        };
        // Même site : pas besoin de se reconnecter à Microsoft
        if let Some(old) = old.filter(|o| o.site_url == site) {
            drive.remote = old.remote.clone();
            self.sp_replace(&old, drive);
            return;
        }
        drive.remote = sharepoint::unique_remote_name(&name);
        let (tx, rx) = mpsc::channel();
        let pid: sharepoint::ChildPid = Arc::new(Mutex::new(None));
        let params = sharepoint::SetupParams {
            remote: drive.remote.clone(),
            site_url: site,
            client_id: d.client_id.clone(),
            client_secret: d.client_secret.clone(),
            tenant: d.tenant.clone(),
        };
        let (pid2, ctx) = (pid.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            sharepoint::run_setup(params, tx, pid2);
            ctx.request_repaint();
        });
        d.error = None;
        d.work = Some(SpWork { rx, pid, log: Vec::new(), link: None, ask: None, drive });
        self.sp_dialog = Some(d);
    }

    /// Connexion réussie : le disque est enregistré, monté et ouvert
    fn sp_finish(&mut self, editing: Option<&str>, drive: Drive) {
        if let Some(old) = editing.and_then(|n| self.sp_find(n)) {
            // Nouveau site pour un disque existant : l'ancienne connexion est retirée
            self.sp_drives.retain(|x| x.name != old.name);
            let mp = old.mount_point.clone();
            std::thread::spawn(move || {
                if sharepoint::is_mounted(&mp) {
                    let _ = sharepoint::unmount(&mp, false);
                }
                let _ = sharepoint::delete_remote(&old.remote);
            });
        }
        self.sp_drives.push(drive.clone());
        self.sp_save();
        self.sp_mount(drive, true);
    }

    /// Modification sans nouvelle connexion ; le disque est remonté si son
    /// dossier, son sous-dossier ou la lecture seule ont changé
    fn sp_replace(&mut self, old: &Drive, new: Drive) {
        let remount = old.mount_point != new.mount_point || old.subpath != new.subpath || old.read_only != new.read_only;
        if let Some(slot) = self.sp_drives.iter_mut().find(|x| x.name == old.name) {
            *slot = new.clone();
        }
        self.sp_save();
        if remount && sharepoint::is_mounted(&old.mount_point) {
            if self.current.starts_with(&old.mount_point) {
                self.navigate(network_path());
            }
            if !self.sp_busy.insert(new.name.clone()) {
                return;
            }
            let (tx, ctx, old_mp) = (self.sp_tx.clone(), self.ctx.clone(), old.mount_point.clone());
            std::thread::spawn(move || {
                let result = sharepoint::unmount(&old_mp, false)
                    .and_then(|_| sharepoint::mount(&new))
                    .map(|_| new.mount_point.clone());
                let _ = tx.send(SpDone::Mounted { name: new.name, result, open: false });
                ctx.request_repaint();
            });
        } else {
            self.info(tf!("Disque « {} » enregistré", new.name));
        }
    }
}

/// Contenu de la fenêtre pendant la connexion : explication, étapes, choix
fn sp_work_ui(ui: &mut egui::Ui, w: &mut SpWork) {
    ui.label(t!("Une page Microsoft s'ouvre dans le navigateur. Connectez-vous avec votre compte habituel, puis revenez ici."));
    ui.add_space(8.0);
    for line in w.log.iter().rev().take(4).rev() {
        ui.label(RichText::new(line.as_str()).small().weak());
    }
    if let Some(link) = &w.link {
        ui.add_space(4.0);
        ui.hyperlink_to(t!("Le navigateur ne s'ouvre pas ? Ouvrir la page de connexion"), link);
    }
    match w.ask.as_mut() {
        Some(a) => {
            ui.add_space(8.0);
            ui.label(RichText::new(a.title.as_str()).strong());
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                for (i, (_, help)) in a.options.iter().enumerate() {
                    ui.radio_value(&mut a.choice, i, help.as_str());
                }
            });
        }
        None => {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(t!("En attente de Microsoft 365…")).weak());
            });
        }
    }
}
