//! Coffres Cryptomator dans Arbora : fenêtre du mot de passe, ouverture du coffre,
//! verrouillage en arrière-plan. Le travail avec Cryptomator CLI est dans
//! `crate::cryptomator` ; ici, seulement l'interface et le suivi des fils.
//!
//! Arbora — créé par Roberto Segalla (RSE).

use super::*;
use crate::cryptomator;

/// Fin d'un déverrouillage ou d'un verrouillage lancé en arrière-plan
pub(super) enum CmDone {
    Locked { name: String, mount: PathBuf, result: Result<(), String> },
}

/// Fenêtre « Déverrouiller le coffre »
pub(super) struct CmDialog {
    vault: PathBuf,
    name: String,
    password: String,
    focus: bool,
    error: Option<String>,
    /// Déverrouillage en cours : résultat attendu (dossier de montage)
    work: Option<Receiver<Result<PathBuf, String>>>,
    /// Cryptomator CLI (et WinFsp sous Windows) en place ; vérifié à l'ouverture de
    /// la fenêtre et après l'installation, pas à chaque image
    ready: bool,
    /// Installation en cours : étapes, résultat, dernière étape affichée
    install: Option<(Receiver<String>, Receiver<Result<PathBuf, String>>, String)>,
}

impl CmDialog {
    fn new(vault: PathBuf) -> Self {
        let name = cryptomator::vault_name(&vault);
        CmDialog { vault, name, password: String::new(), focus: true, error: None, work: None, ready: cryptomator::ready(), install: None }
    }
}

impl FileManager {
    /// Ce dossier est-il un coffre à déverrouiller avant de l'ouvrir ?
    pub(super) fn cm_target(&self, p: &Path) -> bool {
        self.cm_raw.as_deref() != Some(p) && cryptomator::is_vault(p)
    }

    /// Ouvre un coffre : déjà ouvert, on y va ; sinon on demande le mot de passe
    pub(super) fn cm_open(&mut self, vault: PathBuf) {
        // Peut-être déjà ouvert dans une autre fenêtre d'Arbora
        cryptomator::rescan();
        match cryptomator::mount_of(&vault) {
            Some(mp) => self.navigate(mp),
            None => self.cm_dialog = Some(CmDialog::new(vault)),
        }
    }

    /// Verrouille en arrière-plan le coffre monté dans `mount`
    pub(super) fn cm_lock(&mut self, mount: PathBuf, force: bool) {
        if !self.cm_busy.insert(mount.clone()) {
            return;
        }
        let vault = cryptomator::vault_of_mount(&mount);
        let name = vault.as_deref().map(cryptomator::vault_name).unwrap_or_default();
        // On quitte le coffre : retour au dossier chiffré (son dossier parent)
        if self.current.starts_with(&mount) {
            let back = vault.as_deref().and_then(Path::parent).map(Path::to_path_buf).or_else(dirs::home_dir);
            if let Some(b) = back {
                self.navigate(b);
            }
        }
        let (tx, ctx) = (self.cm_tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = cryptomator::lock(&mount, force);
            let _ = tx.send(CmDone::Locked { name, mount, result });
            ctx.request_repaint();
        });
    }

    /// Résultats des verrouillages
    pub(super) fn cm_poll(&mut self) {
        while let Ok(done) = self.cm_rx.try_recv() {
            match done {
                CmDone::Locked { name, mount, result } => {
                    self.cm_busy.remove(&mount);
                    self.side_dirty = true;
                    match result {
                        Ok(()) => self.info(tf!("Coffre « {} » verrouillé", name)),
                        // Fichier encore ouvert : on propose de forcer
                        Err(e) => self.cm_force = Some((mount, name, e)),
                    }
                }
            }
        }
    }

    /// Fenêtres des coffres : mot de passe, verrouillage forcé
    pub(super) fn cryptomator_ui(&mut self, ctx: &egui::Context) {
        if let Some((mount, name, err)) = self.cm_force.take() {
            let heading = tf!("Verrouillage de « {} » impossible", name);
            match dialog::alert(
                ctx,
                &self.palette,
                &dialog::Alert {
                    id: "cm_forcer",
                    heading: &heading,
                    body: &err,
                    buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Forcer le verrouillage"), dialog::Look::Destructive)],
                    cancel: 0,
                    default: None,
                },
                |ui| {
                    ui.label(RichText::new(t!("Un document encore ouvert dans ce coffre ne pourra plus être enregistré.")).small().weak());
                },
            ) {
                Some(1) => self.cm_lock(mount, true),
                Some(_) => {}
                None => self.cm_force = Some((mount, name, err)),
            }
            return;
        }
        self.cm_dialog_ui(ctx);
    }

    fn cm_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.cm_dialog.take() else { return };

        // Déverrouillage en cours : résultat de Cryptomator CLI
        if let Some(rx) = &d.work {
            match rx.try_recv() {
                Ok(Ok(mp)) => {
                    cryptomator::wipe(d.password);
                    self.side_dirty = true;
                    self.info(tf!("Coffre « {} » déverrouillé", d.name));
                    self.navigate(mp);
                    return;
                }
                Ok(Err(e)) => {
                    d.work = None;
                    d.error = Some(e);
                    d.focus = true;
                }
                Err(_) => ctx.request_repaint_after(Duration::from_millis(150)),
            }
        }

        // Installation en cours : étapes et résultat
        let mut installed = None;
        if let Some((steps, done, last)) = d.install.as_mut() {
            while let Ok(s) = steps.try_recv() {
                *last = s;
            }
            if let Ok(r) = done.try_recv() {
                installed = Some(r);
            } else {
                ctx.request_repaint_after(Duration::from_millis(300));
            }
        }
        match installed {
            Some(Ok(_)) => {
                d.install = None;
                d.ready = cryptomator::ready();
                d.focus = true;
                self.info(t!("Cryptomator CLI est installé"));
            }
            Some(Err(e)) => {
                d.install = None;
                d.ready = cryptomator::ready();
                d.error = Some(e);
            }
            None => {}
        }

        let working = d.work.is_some() || d.install.is_some();
        let heading = tf!("Déverrouiller « {} »", d.name);
        // Le dernier bouton est toujours l'action principale (Entrée)
        // Rien n'est téléchargé sans l'accord explicite de l'utilisateur
        let form_buttons = [
            (if d.ready { t!("Annuler") } else { t!("Non merci") }, dialog::Look::Normal),
            (t!("Voir les fichiers chiffrés"), dialog::Look::Normal),
            (if d.ready { t!("Déverrouiller") } else { t!("Télécharger et installer") }, dialog::Look::Suggested),
        ];
        let wait_buttons = [(t!("Annuler"), dialog::Look::Normal)];
        let buttons: &[(&str, dialog::Look)] = if working { &wait_buttons } else { &form_buttons };
        let red = ctx.style().visuals.error_fg_color;
        let body = if d.install.is_some() {
            t!("Installation de Cryptomator CLI…")
        } else if d.work.is_some() {
            t!("Ouverture du coffre…")
        } else if !d.ready {
            t!("Ce dossier est un coffre Cryptomator chiffré. Pour l'ouvrir, il manque un programme sur cet ordinateur.")
        } else {
            t!("Ce dossier est un coffre Cryptomator chiffré.")
        };

        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "cryptomator",
                heading: &heading,
                body,
                buttons,
                cancel: 0,
                default: if working { None } else { Some(2) },
            },
            |ui| {
                if let Some((_, _, last)) = &d.install {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(last.as_str()).small().weak());
                    });
                    return;
                }
                if working {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(t!("Cryptomator calcule la clé, cela prend quelques secondes.")).small().weak());
                    });
                    return;
                }
                if !d.ready {
                    // Première fois : Arbora propose d'installer ce qu'il faut
                    // Explications simples : ce qui manque, d'où il vient, ce qui se passe
                    if !cryptomator::available() {
                        ui.label(t!("Arbora a besoin de Cryptomator CLI, un petit programme gratuit fait par Cryptomator. Il sert à ouvrir le coffre avec votre mot de passe."));
                        ui.add_space(4.0);
                        ui.label(t!("Si vous acceptez, Arbora le télécharge depuis la page officielle de Cryptomator (environ 45 Mo) et l'installe dans votre dossier personnel. Aucun mot de passe d'administrateur n'est demandé."));
                    }
                    if !cryptomator::winfsp_installed() {
                        ui.add_space(4.0);
                        ui.label(t!("Windows a aussi besoin de WinFsp, qui fait apparaître le coffre comme un dossier. Windows vous demandera une autorisation pour l'installer."));
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(t!("Rien n'est téléchargé sans votre accord. Ce n'est à faire qu'une fois.")).small().weak());
                    if let Some(e) = &d.error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(e.as_str()).small().color(red));
                    }
                    return;
                }
                ui.label(t!("Mot de passe"));
                let r = ui.add(egui::TextEdit::singleline(&mut d.password).password(true).desired_width(f32::INFINITY));
                if d.focus {
                    r.request_focus();
                    d.focus = false;
                }
                if let Some(e) = &d.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(e.as_str()).small().color(red));
                }
            },
        );

        match answer {
            // Annuler ou Échap. Un déverrouillage déjà lancé se termine en arrière-plan :
            // le coffre apparaît alors dans la barre latérale, prêt à être verrouillé.
            // Une installation en cours se termine aussi.
            Some(0) => cryptomator::wipe(d.password),
            Some(1) if !working => {
                cryptomator::wipe(d.password);
                self.cm_raw = Some(d.vault.clone());
                self.navigate(d.vault);
            }
            Some(2) if !working && !d.ready => {
                // Téléchargement et installation dans un fil
                let (steps_tx, steps_rx) = mpsc::channel();
                let (done_tx, done_rx) = mpsc::channel();
                let ctx2 = self.ctx.clone();
                std::thread::spawn(move || {
                    let r = cryptomator::install(steps_tx);
                    let _ = done_tx.send(r);
                    ctx2.request_repaint();
                });
                d.error = None;
                d.install = Some((steps_rx, done_rx, t!("Recherche de la dernière version…").to_string()));
                self.cm_dialog = Some(d);
            }
            Some(2) if !working => {
                if d.password.is_empty() {
                    d.error = Some(t!("Tapez le mot de passe du coffre.").to_string());
                    d.focus = true;
                } else {
                    // Le mot de passe part au fil ; celui de la fenêtre est effacé
                    let pw = std::mem::take(&mut d.password);
                    let (tx, rx) = mpsc::channel();
                    let (vault, ctx2) = (d.vault.clone(), self.ctx.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(cryptomator::unlock(&vault, pw));
                        ctx2.request_repaint();
                    });
                    d.error = None;
                    d.work = Some(rx);
                }
                self.cm_dialog = Some(d);
            }
            _ => self.cm_dialog = Some(d),
        }
    }
}
