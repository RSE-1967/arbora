//! Préférences d'Arbora, réglées dans la fenêtre Préférences (menu ☰ ou Ctrl+,).
//!
//! Elles sont enregistrées dans un fichier texte simple, une préférence par ligne :
//! `~/.config/arbora/preferences` sous Linux, `%APPDATA%\arbora\preferences`
//! sous Windows. Le fichier peut être modifié à la main ; une ligne inconnue ou mal
//! écrite est ignorée.
//!
//! Sous GNOME, les réglages communs avec Nautilus (vue, tri, clic, miniatures…) restent
//! ceux de GNOME : la fenêtre Préférences les modifie pour les deux applications. Ce
//! fichier sert alors seulement aux réglages propres à Arbora (terminal, démarrage,
//! molette…). Sur les autres systèmes, il garde tout.

use std::path::{Path, PathBuf};

/// Miniatures : toujours, fichiers locaux seulement, jamais
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Thumbs {
    Always,
    LocalOnly,
    Never,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    // --- Propres à Arbora ---
    /// Langue de l'interface : "" langue du système, ou « fr », « en », « de », « it »
    pub language: String,
    /// Terminal : "" automatique, identifiant connu (« ghostty »), ou « custom »
    pub terminal: String,
    /// Commande personnalisée ; %d est remplacé par le dossier
    pub terminal_cmd: String,
    /// Rouvrir le dernier dossier au démarrage (sinon : dossier personnel)
    pub start_last: bool,
    pub last_folder: Option<PathBuf>,
    /// Dossiers des onglets ouverts à la fermeture
    pub tabs: Vec<PathBuf>,
    /// Panneau d'aperçu affiché au démarrage
    pub show_preview: bool,
    /// Largeur du panneau d'aperçu, en % de la largeur de la fenêtre
    pub preview_pct: f32,
    /// Pas de la molette, en multiple du pas d'egui (40 points)
    pub scroll_speed: f32,
    /// Mise à jour automatique du dossier affiché
    pub auto_refresh: bool,
    /// Demander confirmation avant de mettre à la corbeille
    pub confirm_trash: bool,
    /// Double clic sur une archive : « demander », « extraire » ou « ouvrir »
    pub archive_open: String,
    /// Critères de tri choisis (« type+,date-,nom+ ») ; vide : tri par défaut du système
    pub sort: String,
    /// Ordre des noms : « gnome » (GNOME Fichiers) ou « windows » (Explorateur) ;
    /// vide : celui du système
    pub name_order: String,
    /// Fichiers texte au double clic : « arbora » (éditeur intégré) ou « systeme »
    pub text_editor: String,
    /// Vue en colonnes (Finder) par défaut, à la place de la grille ou de la liste
    pub columns_view: bool,
    /// Taille des icônes de la grille en pixels ; 0 = celle de GNOME (Nautilus)
    pub grid_icon: u32,
    /// Dossiers toujours en tête et par nom, quel que soit le tri des fichiers
    pub dirs_by_name: bool,
    /// Barre « Trier par … puis … » au-dessus de la grille et des colonnes
    pub sort_bar: bool,
    /// Portée de la recherche : « dossier », « sous-dossiers » ou « partout »
    pub search_scope: String,
    /// Dossiers parcourus par la recherche « Partout » ; vide : le dossier personnel
    pub search_roots: Vec<PathBuf>,
    /// Noms de dossiers jamais parcourus par la recherche, séparés par des virgules
    pub search_exclude: String,

    // --- Communs avec Nautilus (utilisés hors GNOME) ---
    pub grid_view: bool,
    pub show_hidden: bool,
    pub dirs_first: bool,
    pub single_click: bool,
    pub detailed_dates: bool,
    pub thumbnails: Thumbs,
    pub item_counts: bool,
    pub delete_permanently: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            terminal: String::new(),
            terminal_cmd: String::new(),
            start_last: false,
            last_folder: None,
            tabs: Vec::new(),
            show_preview: true,
            preview_pct: 30.0,
            scroll_speed: 2.0,
            auto_refresh: true,
            confirm_trash: false,
            archive_open: "demander".into(),
            sort: String::new(),
            name_order: String::new(),
            text_editor: "systeme".into(),
            columns_view: false,
            grid_icon: 0,
            dirs_by_name: false,
            sort_bar: false,
            search_scope: "dossier".into(),
            search_roots: Vec::new(),
            search_exclude: String::new(),
            language: String::new(),
            grid_view: true,
            show_hidden: false,
            dirs_first: true,
            single_click: false,
            detailed_dates: false,
            thumbnails: Thumbs::LocalOnly,
            item_counts: true,
            delete_permanently: false,
        }
    }
}

fn yes(v: &str) -> Option<bool> {
    match v {
        "oui" | "true" | "1" => Some(true),
        "non" | "false" | "0" => Some(false),
        _ => None,
    }
}

fn b(v: bool) -> &'static str {
    if v {
        "oui"
    } else {
        "non"
    }
}

impl Settings {
    /// Ordre des noms de l'Explorateur de Windows ? Par défaut, celui du système.
    pub fn windows_names(&self) -> bool {
        match self.name_order.as_str() {
            "windows" => true,
            "gnome" => false,
            _ => cfg!(windows),
        }
    }

    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let flag = |dst: &mut bool| {
                if let Some(x) = yes(v) {
                    *dst = x;
                }
            };
            match k {
                "langue" => s.language = v.to_string(),
                "terminal" => s.terminal = v.to_string(),
                "commande_terminal" => s.terminal_cmd = v.to_string(),
                "demarrage" => s.start_last = v == "dernier",
                "dernier_dossier" => s.last_folder = (!v.is_empty()).then(|| PathBuf::from(v)),
                // Chemins séparés par des tabulations
                "onglets" => s.tabs = v.split('\t').map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from).collect(),
                "apercu" => flag(&mut s.show_preview),
                "largeur_apercu" => {
                    if let Ok(x) = v.trim_end_matches('%').trim().parse::<f32>() {
                        s.preview_pct = x.clamp(15.0, 70.0);
                    }
                }
                "molette" => {
                    if let Ok(x) = v.parse::<f32>() {
                        s.scroll_speed = x.clamp(0.5, 5.0);
                    }
                }
                "mise_a_jour_auto" => flag(&mut s.auto_refresh),
                "confirmer_corbeille" => flag(&mut s.confirm_trash),
                "tri" => s.sort = v.to_string(),
                "ordre_noms" => s.name_order = v.to_string(),
                "editeur_texte" => s.text_editor = v.to_string(),
                "vue_colonnes" => flag(&mut s.columns_view),
                "taille_icones_grille" => s.grid_icon = v.parse().unwrap_or(0).min(512),
                "dossiers_par_nom" => flag(&mut s.dirs_by_name),
                "barre_tri" => flag(&mut s.sort_bar),
                "portee_recherche" => s.search_scope = v.to_string(),
                "recherche_partout" => {
                    s.search_roots = v.split('\t').map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from).collect()
                }
                "recherche_ignorer" => s.search_exclude = v.to_string(),
                "archives" => {
                    if matches!(v, "demander" | "extraire" | "ouvrir") {
                        s.archive_open = v.to_string();
                    }
                }
                "vue" => s.grid_view = v != "liste",
                "fichiers_caches" => flag(&mut s.show_hidden),
                "dossiers_d_abord" => flag(&mut s.dirs_first),
                "clic_simple" => flag(&mut s.single_click),
                "dates_detaillees" => flag(&mut s.detailed_dates),
                "miniatures" => {
                    s.thumbnails = match v {
                        "toujours" => Thumbs::Always,
                        "jamais" => Thumbs::Never,
                        _ => Thumbs::LocalOnly,
                    }
                }
                "nombre_elements" => flag(&mut s.item_counts),
                "supprimer_definitivement" => flag(&mut s.delete_permanently),
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        let thumbs = match self.thumbnails {
            Thumbs::Always => "toujours",
            Thumbs::LocalOnly => "locaux",
            Thumbs::Never => "jamais",
        };
        let last = self.last_folder.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        let tabs = self.tabs.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\t");
        let name_order = &self.name_order;
        let text_editor = &self.text_editor;
        let roots = self.search_roots.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\t");
        format!(
            "# Préférences d'Arbora (modifiables aussi dans Préférences, Ctrl+,)\n\
             langue = {}\n\
             terminal = {}\n\
             commande_terminal = {}\n\
             demarrage = {}\n\
             dernier_dossier = {last}\n\
             onglets = {tabs}\n\
             apercu = {}\n\
             largeur_apercu = {:.0}\n\
             molette = {:.1}\n\
             mise_a_jour_auto = {}\n\
             confirmer_corbeille = {}\n\
             archives = {}\n\
             tri = {}\n\
             ordre_noms = {name_order}\n\
             editeur_texte = {text_editor}\n\
             vue_colonnes = {}\n\
             taille_icones_grille = {}\n\
             dossiers_par_nom = {}\n\
             barre_tri = {}\n\
             portee_recherche = {}\n\
             recherche_partout = {roots}\n\
             recherche_ignorer = {}\n\
             \n\
             # Réglages communs avec Nautilus (sous GNOME, ce sont ceux de GNOME qui comptent)\n\
             vue = {}\n\
             fichiers_caches = {}\n\
             dossiers_d_abord = {}\n\
             clic_simple = {}\n\
             dates_detaillees = {}\n\
             miniatures = {thumbs}\n\
             nombre_elements = {}\n\
             supprimer_definitivement = {}\n",
            self.language,
            self.terminal,
            self.terminal_cmd,
            if self.start_last { "dernier" } else { "personnel" },
            b(self.show_preview),
            self.preview_pct,
            self.scroll_speed,
            b(self.auto_refresh),
            b(self.confirm_trash),
            self.archive_open,
            self.sort,
            b(self.columns_view),
            self.grid_icon,
            b(self.dirs_by_name),
            b(self.sort_bar),
            self.search_scope,
            self.search_exclude,
            if self.grid_view { "grille" } else { "liste" },
            b(self.show_hidden),
            b(self.dirs_first),
            b(self.single_click),
            b(self.detailed_dates),
            b(self.item_counts),
            b(self.delete_permanently),
        )
    }

    pub fn load(path: &Path) -> Settings {
        std::fs::read_to_string(path).map(|t| Settings::parse(&t)).unwrap_or_default()
    }

    /// Écrit dans un fichier temporaire puis le renomme : jamais de fichier à moitié écrit
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aller_retour() {
        let mut s = Settings::default();
        s.terminal = "custom".into();
        s.terminal_cmd = "flatpak run com.mitchellh.ghostty --working-directory=%d".into();
        s.start_last = true;
        s.last_folder = Some(PathBuf::from("/home/a/Documents/Cours 2026"));
        s.scroll_speed = 3.0;
        s.grid_view = false;
        s.thumbnails = Thumbs::Never;
        s.confirm_trash = true;
        s.preview_pct = 45.0;
        s.archive_open = "extraire".into();
        s.sort = "type+,date-".into();
        s.columns_view = true;
        s.grid_icon = 128;
        s.sort_bar = true;
        s.dirs_by_name = true;
        s.language = "de".into();
        s.tabs = vec![PathBuf::from("/home/a/Cours"), PathBuf::from("/home/a/Mes documents")];
        s.search_scope = "partout".into();
        s.search_roots = vec![PathBuf::from("/home/a"), PathBuf::from("/media/a/Clé USB")];
        s.search_exclude = "Calibre, node_modules".into();
        assert_eq!(Settings::parse(&s.to_text()), s);
    }

    #[test]
    fn fichier_modifie_a_la_main() {
        let s = Settings::parse("# essai\nmolette = 9\nvue=liste\nclic_simple = peut-être\nligne sans égal\ninconnu = 3\n");
        assert_eq!(s.scroll_speed, 5.0);
        assert!(!s.grid_view);
        assert!(!s.single_click);
        assert_eq!(Settings::parse(""), Settings::default());
    }

    #[test]
    fn enregistrement() {
        let d = std::env::temp_dir().join(format!("fichiers-prefs-{}", std::process::id()));
        let f = d.join("sous/preferences");
        let mut s = Settings::default();
        s.terminal = "ghostty".into();
        s.save(&f).unwrap();
        assert_eq!(Settings::load(&f).terminal, "ghostty");
        assert_eq!(Settings::load(&d.join("absent")), Settings::default());
        let _ = std::fs::remove_dir_all(&d);
    }
}
