//! Interface de l'application : fenêtre, barre latérale, barre d'outils, vues liste et
//! grille, aperçu, menus, dialogues, onglets, clavier et souris.
//!
//! Fonctionnement d'une image (voir `FileManager::update`) :
//! 1. lire les résultats des fils de travail (`poll_*`) ;
//! 2. dessiner les panneaux ; les clics et les touches ne modifient rien directement,
//!    ils ajoutent une `Action` à une liste ;
//! 3. appliquer les actions (`FileManager::apply`), une fois le dessin terminé.
//!
//! Ce découpage évite de modifier l'état pendant qu'il est emprunté pour le dessin.
//! Tout ce qui peut être lent (disque, réseau, processus externes) part dans un fil
//! séparé qui renvoie son résultat par un canal `mpsc`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, FontId, Key, Layout, Pos2, Rect, RichText, Sense, Vec2};

use crate::create::{self, NewKind};
use crate::fs_ops::{self, name_of, Entry};
use crate::kinds::FileKind;
use crate::preview::{self, Preview};
use crate::desktop::{self, Desktop};
use crate::icons::Icons;
use crate::gnome::{self, GnomeSettings, WinButton};
use crate::theme::{self, Palette, SystemPrefs};
use crate::thumbs::{Thumb, Thumbs};
use crate::winassoc;
use crate::settings::{self, Settings};
use crate::dialog;
use crate::sorting::{SortBy, SortChain};
use crate::archive;
use crate::{apps, cryptomator, favorites, network, ops, search, sharepoint, tags};

// Disques SharePoint : fenêtres et suivi des montages (src/app/sharepoint_ui.rs)
mod sharepoint_ui;
use sharepoint_ui::{SpDialog, SpDone};
// Coffres Cryptomator : mot de passe et verrouillage (src/app/cryptomator_ui.rs)
mod cryptomator_ui;
use cryptomator_ui::{CmDialog, CmDone};
// Éditeur de texte intégré (src/app/editor_ui.rs)
mod editor_ui;
use editor_ui::Editor;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc;
use std::sync::mpsc::Receiver;

/// Clic sans prise de focus clavier : les flèches et raccourcis restent à l'application.
/// Les éléments se cliquent et se glissent, sans prendre le focus clavier
const ITEM_SENSE: Sense = Sense { click: true, drag: true, focusable: false };

fn search_id() -> egui::Id {
    egui::Id::new("barre_recherche")
}

pub fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(8.0, 4.0);
    style.spacing.menu_margin = egui::Margin::same(6.0);
    ctx.set_style(style);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    List,
    Grid,
    /// Colonnes à la façon du Finder : un dossier par colonne, du dossier de départ
    /// jusqu'au dossier affiché
    Columns,
}

/// Sélection à faire dès que le dossier qui vient d'être ouvert est lu
enum PendingSelect {
    /// Cet élément (le dossier d'où l'on vient, le fichier cliqué dans une colonne)
    Path(PathBuf),
    /// Le premier élément (flèche droite dans la vue en colonnes)
    First,
}

/// Contenu lu en arrière-plan pour une colonne de la vue en colonnes
type ColumnLoad = (PathBuf, Vec<Entry>);

/// Un élément se trie par son nom (clé précalculée), son type, sa taille, sa date
impl crate::sorting::Sortable for Entry {
    fn sort_key(&self) -> &str {
        &self.key
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn kind_label(&self) -> &str {
        self.kind.label()
    }
    fn is_dir(&self) -> bool {
        self.is_dir
    }
    fn amount(&self) -> Option<u64> {
        if self.is_dir {
            self.child_count.map(|n| n as u64)
        } else {
            Some(self.size)
        }
    }
    fn modified(&self) -> Option<std::time::SystemTime> {
        self.modified
    }
}

struct NewDialog {
    kind: NewKind,
    name: String,
    content: String,
    focus: bool,
}

struct RenameDialog {
    path: PathBuf,
    name: String,
    focus: bool,
}

#[derive(Clone)]
struct Clip {
    paths: Vec<PathBuf>,
    cut: bool,
}

/// Noms en double lors d'une copie ou d'un déplacement : les conflits sont posés un
/// par un (remplacer, garder les deux, ignorer, annuler), puis l'opération démarre
struct Conflicts {
    kind: ops::OpKind,
    undo: bool,
    dir: PathBuf,
    /// Source et destination ; `None` = conflit pas encore réglé
    items: Vec<(PathBuf, Option<PathBuf>)>,
    /// Destinations existantes à remplacer (corbeille avant l'opération)
    replace: Vec<PathBuf>,
    /// « Appliquer à tous les conflits »
    all: bool,
    /// Nom proposé pour « Garder les deux », modifiable
    name: String,
    /// Conflit pour lequel `name` a été préparé
    name_for: Option<usize>,
    focus: bool,
    /// Descriptions des deux éléments (lues une fois par conflit, pas à chaque image :
    /// compter le contenu d'un gros dossier 60 fois par seconde figeait la fenêtre)
    /// : (conflit, fusion, l'existant est un dossier, existant, nouveau)
    info: Option<(usize, bool, bool, String, String)>,
}

/// Réponse à un conflit de noms
#[derive(Clone, Copy, PartialEq)]
enum Resolve {
    Skip,
    KeepBoth,
    Replace,
}

/// « Ouvrir avec une autre application »
struct OpenDialog {
    files: Vec<PathBuf>,
    /// Type MIME (Linux) ou extension « .pdf » (Windows)
    mime: String,
    recommended: Vec<apps::AppInfo>,
    others: Vec<apps::AppInfo>,
    chosen: Option<String>,
    always: bool,
    filter: String,
    /// Windows : associations propres à Arbora (voir winassoc)
    win: bool,
    /// Windows : applications lues dans le registre, en arrière-plan
    loading: Option<mpsc::Receiver<(Vec<winassoc::WinApp>, Vec<winassoc::WinApp>)>>,
    /// Windows : programme choisi avec « Parcourir… »
    browse: Option<mpsc::Receiver<Option<PathBuf>>>,
    /// Pourquoi la fenêtre s'est ouverte d'elle-même (aucune application, échec)
    note: Option<String>,
    /// Application actuelle pour ce type (marquée « par défaut » dans la liste)
    current: Option<String>,
    /// Windows : toutes les applications du registre, en arrière-plan
    all_loading: Option<mpsc::Receiver<Vec<winassoc::WinApp>>>,
    all_shown: bool,
    /// Linux : commande saisie à la main (« Autre commande… »)
    custom: Option<String>,
}

/// Fin d'une ouverture lancée en arrière-plan
enum OpenDone {
    /// Double clic : fichier et résultat
    Default(PathBuf, Result<(), apps::OpenError>),
    /// Application choisie : nom et résultat
    App(String, Result<(), String>),
}

/// Windows : entrée « Application par défaut de Windows » de la boîte « Ouvrir avec »
const WIN_DEFAULT: &str = "::windows";
/// Entrée « Éditeur d'Arbora » de la boîte « Ouvrir avec » (fichiers texte)
const ARBORA_EDITOR: &str = "::arbora-editeur";

/// L'éditeur d'Arbora, présenté comme une application dans « Ouvrir avec »
fn arbora_editor_app() -> apps::AppInfo {
    apps::AppInfo { id: ARBORA_EDITOR.into(), name: t!("Éditeur d'Arbora").into(), icon: None, path: PathBuf::new() }
}

/// Délai du double clic choisi dans le système, en millisecondes
fn system_double_click_ms(g: &gnome::GnomeSettings) -> u32 {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn GetDoubleClickTime() -> u32;
        }
        let _ = g;
        // Réglage de la souris dans les paramètres de Windows (500 ms par défaut)
        unsafe { GetDoubleClickTime() }
    }
    #[cfg(not(windows))]
    {
        g.double_click_ms
    }
}

/// Windows : une application du registre présentée comme une application Linux.
/// L'identifiant est la ligne de commande.
fn win_app_info(a: &winassoc::WinApp) -> apps::AppInfo {
    apps::AppInfo {
        id: a.command.clone(),
        name: a.name.clone(),
        icon: None,
        path: PathBuf::from(winassoc::split_command(&a.command).0),
    }
}

/// Fenêtre Propriétés
struct PropsDialog {
    path: PathBuf,
    entry: Option<Entry>,
    mime: String,
    stats: Option<(u64, u64, u64)>,
    stats_rx: Option<mpsc::Receiver<(u64, u64, u64)>>,
    accessed: Option<std::time::SystemTime>,
    created: Option<std::time::SystemTime>,
    mode: Option<u32>,
}

struct CompressDialog {
    paths: Vec<PathBuf>,
    name: String,
    focus: bool,
    format: archive::Format,
}

/// Une ligne du dialogue « Étiquettes » : 0 aucun élément, 1 certains, 2 tous
struct TagRow {
    name: String,
    color: u8,
    before: u8,
    now: u8,
}

/// Étape de la fenêtre « Gérer les étiquettes »
enum MgrStep {
    /// Liste des étiquettes ; l'étiquette choisie montre ses actions
    List(Option<String>),
    /// Saisie du nouveau nom (renommer ou fusionner)
    Rename { from: String, to: String, focus: bool },
    /// Éléments trouvés, à vérifier avant d'appliquer
    Confirm(Box<TagConfirm>),
}

struct TagConfirm {
    op: tags::TagOp,
    /// Éléments trouvés ; la case décochée les laisse de côté
    found: Vec<(PathBuf, bool)>,
    /// Dossiers parcourus en plus de l'index
    roots: Vec<PathBuf>,
    scan: Option<TagScan>,
    /// Ouverte depuis la liste : Annuler y revient
    from_list: bool,
}

/// Recherche complète en cours (fil séparé)
struct TagScan {
    rx: mpsc::Receiver<Vec<PathBuf>>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    seen: Arc<std::sync::atomic::AtomicUsize>,
}

/// Renommage, fusion ou suppression en cours sur les fichiers (fil séparé)
struct TagJob {
    label: String,
    /// `None` : import d'un fichier d'export, ou étiquettes posées sur une sélection
    op: Option<tags::TagOp>,
    /// Import d'un fichier d'export (message de fin propre à l'import)
    import: bool,
    /// Nombre d'éléments, connu seulement après le parcours des dossiers
    total: Arc<std::sync::atomic::AtomicUsize>,
    done: Arc<std::sync::atomic::AtomicUsize>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    rx: mpsc::Receiver<tags::Applied>,
    /// Liste des étiquettes avant l'opération, pour Ctrl+Z
    before: tags::Snapshot,
}

/// Recherche dans les sous-dossiers ou « Partout », dans un fil séparé
struct SearchRun {
    rx: mpsc::Receiver<Vec<Entry>>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    seen: Arc<std::sync::atomic::AtomicUsize>,
    /// Chemins déjà affichés (un fichier trouvé par l'index puis par le parcours)
    have: HashSet<PathBuf>,
    finished: bool,
}

/// « Suggérer des étiquettes » : analyse en cours (fil séparé)
struct SuggestJob {
    total: Arc<std::sync::atomic::AtomicUsize>,
    done: Arc<std::sync::atomic::AtomicUsize>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    rx: mpsc::Receiver<(usize, Vec<(PathBuf, Vec<tags::Suggestion>)>)>,
}

/// Suggestions à vérifier : un fichier et ses étiquettes proposées (cochables)
struct SuggestReview {
    analysed: usize,
    items: Vec<(PathBuf, Vec<tags::Suggestion>)>,
}

/// Dialogue « Étiquettes… » d'un ou de plusieurs éléments
struct TagDialog {
    paths: Vec<PathBuf>,
    rows: Vec<TagRow>,
    /// Nouvelle étiquette en cours de saisie, et sa couleur
    new_name: String,
    new_color: u8,
    focus: bool,
    /// Appliquer aussi au contenu des dossiers choisis (sous-dossiers compris)
    recursive: bool,
    has_dir: bool,
}

/// Travail d'archive en cours (compression, extraction) : son résultat est l'élément créé
/// Créateur de l'application (fenêtre « À propos », métadonnées)
pub const AUTHOR: &str = "Roberto Segalla (RSE)";
/// Nom de l'application (titre, « À propos », barre de titre)
pub const APP_NAME: &str = "Arbora";

struct BgTask {
    label: String,
    /// Message en cas d'échec (« Extraction impossible »…)
    fail: &'static str,
    rx: mpsc::Receiver<Result<PathBuf, String>>,
}

/// Formats de compression de cette machine, cherchés une seule fois
fn formats() -> &'static [archive::Format] {
    static F: std::sync::OnceLock<Vec<archive::Format>> = std::sync::OnceLock::new();
    F.get_or_init(archive::available_formats)
}

enum Action {
    Select(PathBuf),
    Deselect,
    Open(PathBuf),
    OpenExternal(PathBuf),
    Navigate(PathBuf),
    Back,
    Forward,
    Up,
    Refresh,
    ToggleHidden,
    ToggleView,
    SetView(ViewMode),
    /// Taille des icônes de la grille : un cran de plus (+1) ou de moins (-1)
    GridZoom(i32),
    /// Taille des icônes de la grille : celle de GNOME (Ctrl+0)
    GridZoomReset,
    /// Taille des icônes de la grille : cran choisi avec la glissière
    GridZoomSet(usize),
    /// Vue en colonnes : élément cliqué dans une colonne de gauche (dossier de la
    /// colonne, élément) ; cette colonne devient la dernière
    ColumnSelect(PathBuf, PathBuf),
    /// Vue en colonnes, flèche droite : entrer dans le dossier sélectionné
    ColumnEnter,
    TogglePreview,
    /// Barre « Trier par … » au-dessus de la grille et des colonnes
    ToggleSortBar,
    /// Clic sur un critère : critère unique (ou sens inversé)
    SortBy(SortBy),
    /// Maj+clic : critère suivant de la chaîne
    SortAdd(SortBy),
    SortToggle(usize),
    SortSet(usize, SortBy),
    SortRemove(usize),
    /// Revenir au tri de GNOME Fichiers
    SortReset,
    /// Ordre des noms : Explorateur de Windows (true) ou GNOME Fichiers (false)
    NameOrder(bool),
    /// Dossiers toujours en tête et par nom (oui / non)
    DirsByName(bool),
    StartRename(PathBuf),
    Trash(PathBuf),
    NewFile(NewKind),
    Copy(PathBuf),
    Cut(PathBuf),
    Paste,
    Duplicate(PathBuf),
    CopyPath(PathBuf),
    QuickLook,
    EditPath,
    FocusSearch,
    MoveSelection(isize),
    MakeDefault,
    RestoreDefault,
    ToggleSearch,
    ToggleDirsFirst,
    AddBookmark(PathBuf),
    DeleteNow(PathBuf),
    ToggleStar(PathBuf),
    /// Dialogue des étiquettes des éléments ciblés
    EditTags(PathBuf),
    /// Éléments déposés sur une étiquette de la barre latérale
    AddTag(Vec<PathBuf>, String),
    TagColor(String, u8),
    DeleteTag(String),
    RenameTag(String),
    /// Masquer (vrai) ou afficher de nouveau une étiquette
    HideTag(String, bool),
    ManageTags,
    CancelTagJob,
    /// « Sans filtre » : retour au dernier vrai dossier
    LeaveTagView,
    /// Replier ou déplier une facette de la barre latérale
    ToggleFacet(String),
    /// Suggérer des étiquettes pour les éléments ciblés (dossiers : leur contenu)
    SuggestTags(PathBuf),
    CancelSuggest,
    /// Écrit un fichier d'export des étiquettes dans le dossier affiché
    ExportTags,
    /// Ouvre le dossier d'un élément (vue étiquette, recherche…) et le sélectionne
    OpenLocation(PathBuf),
    /// Importe un fichier d'export (étiquettes ajoutées, rien de retiré)
    ImportTags(PathBuf),
    Click(PathBuf, bool, bool),
    Context(PathBuf),
    SelectAll,
    OpenSelection(PathBuf),
    OpenWithDialog(PathBuf),
    OpenTerminal(PathBuf),
    Properties(PathBuf),
    Compress(PathBuf),
    Restore(PathBuf),
    Mount(String),
    Unmount(PathBuf),
    PdfPage(usize),
    SelectFirst,
    SelectLast,
    /// Copier ou déplacer des éléments vers un dossier (glisser-déposer, Déplacer vers…)
    Transfer(ops::OpKind, Vec<PathBuf>, PathBuf),
    Undo,
    CancelOps,
    MoveTo(PathBuf),
    CopyTo(PathBuf),
    NewTab(PathBuf),
    CloseTab(usize),
    SwitchTab(usize),
    CloseOtherTabs(usize),
    /// Rouvrir le dernier onglet fermé (Ctrl+Maj+T)
    ReopenTab,
    MoveTab(usize, usize),
    SetSelection(Vec<PathBuf>),
    StartDrag(PathBuf),
    /// Ouvrir un dossier dans une autre fenêtre (nouveau processus)
    NewWindow(PathBuf),
    RemoveBookmark(PathBuf),
    RenameBookmark(PathBuf, String),
    /// Demande confirmation, puis vide la corbeille
    EmptyTrash,
    TrashSettings,
    OpenPreferences,
    /// Fenêtre « À propos d'Arbora »
    About,
    /// Extraire une archive : dans le dossier choisi, ou à côté de l'archive
    Extract(PathBuf, archive::Into_, Option<PathBuf>),
    ExtractTo(PathBuf),
    /// Compresser directement, avec le nom proposé
    CompressAs(PathBuf, archive::Format),
    /// Fenêtre de connexion, vide ou remplie d'après une adresse
    Connect(Option<String>),
    ForgetServer(String),
    /// Disques SharePoint : ajouter, modifier, monter et ouvrir, démonter,
    /// supprimer, monter à l'ouverture de session (par nom de disque)
    SpAdd,
    SpEdit(String),
    SpMount(String),
    SpUnmount(String),
    SpDelete(String),
    SpAuto(String),
    /// Verrouiller le coffre Cryptomator monté dans ce dossier
    CmLock(PathBuf),
    /// Ouvrir un fichier texte dans l'éditeur d'Arbora
    EditText(PathBuf),
}

/// Réglages communs avec Nautilus, tels qu'affichés dans la fenêtre Préférences
#[derive(Clone, PartialEq)]
struct Shared {
    grid_view: bool,
    show_hidden: bool,
    dirs_first: bool,
    single_click: bool,
    detailed_dates: bool,
    thumbnails: gnome::ThumbPolicy,
    item_counts: bool,
    delete_permanently: bool,
}

impl Shared {
    fn from_gs(g: &gnome::GnomeSettings) -> Self {
        Shared {
            grid_view: g.grid_view,
            show_hidden: g.show_hidden,
            dirs_first: g.dirs_first,
            single_click: g.single_click,
            detailed_dates: g.detailed_dates,
            thumbnails: g.thumbnails,
            item_counts: g.item_counts,
            delete_permanently: g.delete_permanently,
        }
    }

    fn to_gs(&self, g: &mut gnome::GnomeSettings) {
        g.grid_view = self.grid_view;
        g.show_hidden = self.show_hidden;
        g.dirs_first = self.dirs_first;
        g.single_click = self.single_click;
        g.detailed_dates = self.detailed_dates;
        g.thumbnails = self.thumbnails;
        g.item_counts = self.item_counts;
        g.delete_permanently = self.delete_permanently;
    }

    fn from_settings(s: &Settings) -> Self {
        Shared {
            grid_view: s.grid_view,
            show_hidden: s.show_hidden,
            dirs_first: s.dirs_first,
            single_click: s.single_click,
            detailed_dates: s.detailed_dates,
            thumbnails: match s.thumbnails {
                settings::Thumbs::Always => gnome::ThumbPolicy::Always,
                settings::Thumbs::LocalOnly => gnome::ThumbPolicy::LocalOnly,
                settings::Thumbs::Never => gnome::ThumbPolicy::Never,
            },
            item_counts: s.item_counts,
            delete_permanently: s.delete_permanently,
        }
    }

    fn to_settings(&self, s: &mut Settings) {
        s.grid_view = self.grid_view;
        s.show_hidden = self.show_hidden;
        s.dirs_first = self.dirs_first;
        s.single_click = self.single_click;
        s.detailed_dates = self.detailed_dates;
        s.thumbnails = match self.thumbnails {
            gnome::ThumbPolicy::Always => settings::Thumbs::Always,
            gnome::ThumbPolicy::LocalOnly => settings::Thumbs::LocalOnly,
            gnome::ThumbPolicy::Never => settings::Thumbs::Never,
        };
        s.item_counts = self.item_counts;
        s.delete_permanently = self.delete_permanently;
    }

    /// Clés gsettings modifiées entre `old` et `self` (schéma, clé, valeur)
    fn gsettings_changes(&self, old: &Shared) -> Vec<(&'static str, &'static str, String)> {
        const NAUT: &str = "org.gnome.nautilus.preferences";
        const GTK: &str = "org.gtk.gtk4.Settings.FileChooser";
        let tf = |b: bool| if b { "true".to_string() } else { "false".to_string() };
        let mut v = Vec::new();
        if self.grid_view != old.grid_view {
            v.push((NAUT, "default-folder-viewer", if self.grid_view { "'icon-view'" } else { "'list-view'" }.to_string()));
        }
        if self.show_hidden != old.show_hidden {
            v.push((GTK, "show-hidden", tf(self.show_hidden)));
        }
        if self.dirs_first != old.dirs_first {
            v.push((GTK, "sort-directories-first", tf(self.dirs_first)));
        }
        if self.single_click != old.single_click {
            v.push((NAUT, "click-policy", if self.single_click { "'single'" } else { "'double'" }.to_string()));
        }
        if self.detailed_dates != old.detailed_dates {
            v.push((NAUT, "date-time-format", if self.detailed_dates { "'detailed'" } else { "'simple'" }.to_string()));
        }
        if self.thumbnails != old.thumbnails {
            let t = match self.thumbnails {
                gnome::ThumbPolicy::Always => "'always'",
                gnome::ThumbPolicy::LocalOnly => "'local-only'",
                gnome::ThumbPolicy::Never => "'never'",
            };
            v.push((NAUT, "show-image-thumbnails", t.to_string()));
        }
        if self.item_counts != old.item_counts {
            v.push((NAUT, "show-directory-item-counts", if self.item_counts { "'local-only'" } else { "'never'" }.to_string()));
        }
        if self.delete_permanently != old.delete_permanently {
            v.push((NAUT, "show-delete-permanently", tf(self.delete_permanently)));
        }
        v
    }
}

/// Fenêtre Préférences : copie de travail des réglages
struct PrefsWin {
    shared: Shared,
    settings: Settings,
    terminals: Vec<apps::Terminal>,
    /// Résultat du bouton « Essayer » du terminal
    test: Option<Result<(), String>>,
}

/// Onglet : son dossier, son historique et sa sélection
#[derive(Clone)]
struct Tab {
    /// Identifiant stable (glisser un onglet le déplace sans changer d'identité)
    id: u64,
    current: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    selected: Option<PathBuf>,
    multi: HashSet<PathBuf>,
}

/// Fenêtre « Déplacer vers… » / « Copier vers… »
struct PickDialog {
    /// Choix du dossier où extraire une archive (au lieu de copier ou déplacer)
    extract: bool,
    kind: ops::OpKind,
    sources: Vec<PathBuf>,
    dir: PathBuf,
    path_text: String,
    subdirs: Vec<PathBuf>,
}

/// Opération en cours dans un fil séparé
struct Job {
    run: ops::Running,
    /// Enregistrer l'opération dans l'historique d'annulation
    undo: bool,
}

pub struct FileManager {
    current: PathBuf,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    entries: Vec<Entry>,
    selected: Option<PathBuf>,
    load_error: Option<String>,

    show_hidden: bool,
    view: ViewMode,
    /// Critères de tri, du premier au dernier (« type, puis date, puis nom »)
    sort: SortChain,
    search: String,
    show_preview: bool,
    quicklook: bool,
    preview: Option<Preview>,

    new_dialog: Option<NewDialog>,
    rename: Option<RenameDialog>,
    conflicts: Option<Conflicts>,
    confirm_delete: Option<Vec<PathBuf>>,
    clipboard: Option<Clip>,
    path_edit: Option<String>,
    path_edit_focus: bool,

    status: Option<(String, bool, Instant)>,
    scroll_to_selected: bool,
    grid_cols: usize,

    desktop: Desktop,
    palette: Palette,
    applied: Option<Palette>,
    prefs: SystemPrefs,
    prefs_rx: Option<Receiver<SystemPrefs>>,
    icons: Icons,
    side_items: (Instant, Vec<SideItem>),
    is_default: bool,
    fm_rx: Option<Receiver<FmCmd>>,

    /// Réglages GNOME et Nautilus en vigueur
    gs: GnomeSettings,
    gs_applied: bool,
    /// Barre de titre dessinée par l'application
    csd: bool,
    thumbs: Thumbs,
    searching: bool,
    search_focus: bool,
    /// Dossier d'où la recherche « Sous-dossiers » est partie (retour avec Échap)
    search_origin: PathBuf,
    /// Recherche en cours ou terminée (résultats dans `entries`)
    search_run: Option<SearchRun>,
    /// Texte et portée de la dernière recherche lancée
    search_sent: (String, search::Scope),
    /// Texte vu à l'image précédente, et moment où relancer après une frappe
    search_typed: String,
    search_due: Option<Instant>,

    ctx: egui::Context,
    favorites: Vec<PathBuf>,
    net_available: bool,
    net_rx: Option<mpsc::Receiver<Vec<network::NetItem>>>,
    mount_rx: Option<mpsc::Receiver<(String, Result<PathBuf, String>)>>,
    mounting: Option<String>,
    cred_dialog: Option<CredDialog>,
    server_addr: String,
    /// Serveurs enregistrés (~/.config/arbora/serveurs), sans mot de passe
    servers: Vec<network::Server>,
    /// Fenêtre « Se connecter à un serveur »
    connect: Option<ConnectDialog>,
    /// Mot de passe à mettre dans le trousseau si la connexion réussit
    pending_secret: Option<(String, String, String)>,

    /// Aperçus calculés par un fil de travail ; seul le dernier demandé compte
    preview_tx: mpsc::Sender<(u64, PathBuf, usize, u32)>,
    /// Largeur en pixels des rendus PDF (celle de la zone d'aperçu)
    pdf_px: u32,
    preview_rx: mpsc::Receiver<(u64, Preview)>,
    preview_gen: u64,
    /// Nombre d'éléments des sous-dossiers, compté en arrière-plan
    count_tx: mpsc::Sender<(u64, Vec<(PathBuf, Option<usize>)>)>,
    count_rx: mpsc::Receiver<(u64, Vec<(PathBuf, Option<usize>)>)>,
    dir_gen: u64,
    /// Barre latérale recalculée en arrière-plan (certains signets, comme les dossiers
    /// synchronisés ou chiffrés, peuvent mettre du temps à répondre)
    side_rx: Option<mpsc::Receiver<Vec<SideItem>>>,
    side_dirty: bool,

    /// Sélection multiple (Ctrl+clic, Maj+clic, Ctrl+A) ; `selected` reste l'élément principal
    multi: HashSet<PathBuf>,
    app_index: Option<Arc<apps::AppIndex>>,
    app_rx: Option<mpsc::Receiver<apps::AppIndex>>,
    /// Applications pour l'élément sélectionné (menu « Ouvrir avec … »)
    open_info: Option<(PathBuf, apps::OpenWith)>,
    open_rx: Option<mpsc::Receiver<(PathBuf, apps::OpenWith)>>,
    open_tx: Option<mpsc::Sender<(Arc<apps::AppIndex>, PathBuf)>>,
    /// Résultats des ouvertures lancées en arrière-plan (double clic, « Ouvrir avec »)
    open_done_tx: mpsc::Sender<OpenDone>,
    open_done_rx: Receiver<OpenDone>,
    terminal: Option<apps::Terminal>,
    open_dialog: Option<OpenDialog>,
    props: Option<PropsDialog>,
    compress: Option<CompressDialog>,
    tag_dialog: Option<TagDialog>,
    /// Fenêtre « Gérer les étiquettes » (renommer, fusionner, supprimer)
    tag_mgr: Option<MgrStep>,
    /// Opération sur une étiquette en cours, en arrière-plan
    tag_job: Option<TagJob>,
    suggest_job: Option<SuggestJob>,
    suggest_review: Option<SuggestReview>,
    /// Barre latérale : groupes d'étiquettes et numéro de version des étiquettes
    tag_side: (u64, Vec<tags::Group>),
    /// Compressions et extractions en cours
    tasks: Vec<BgTask>,
    /// Double clic sur une archive : question « Extraire ? »
    archive_ask: Option<PathBuf>,
    /// Copies et déplacements en cours
    jobs: Vec<Job>,
    /// Dossier lent en cours de lecture (numéro de la demande, résultat)
    loading: Option<mpsc::Receiver<(u64, Option<SystemTime>, Result<Vec<Entry>, String>)>>,
    load_gen: u64,
    /// Surveillance du dossier affiché (mise à jour automatique)
    watch: crate::watch::DirWatch,
    /// Date du dossier au moment de sa lecture : évite de relire après nos propres
    /// opérations, déjà prises en compte
    loaded_mtime: Option<SystemTime>,
    /// Relecture automatique : la vue garde l'ancien contenu en attendant
    soft_reload: bool,
    keep_preview: bool,
    /// Sélection en attente de la fin de lecture du dossier
    pending_select: Option<PendingSelect>,
    /// Fenêtre « À propos » ouverte
    about: bool,
    /// Ctrl+molette : geste accumulé depuis le dernier cran
    zoom_acc: f32,
    /// Disques SharePoint configurés (Linux), fenêtre d'ajout, montages en cours
    sp_drives: Vec<sharepoint::Drive>,
    sp_dialog: Option<SpDialog>,
    sp_tx: mpsc::Sender<SpDone>,
    sp_rx: Receiver<SpDone>,
    sp_busy: HashSet<String>,
    /// Confirmation de suppression (nom du disque)
    sp_delete: Option<String>,
    /// Démontage refusé : nom, message, suppression demandée
    sp_force: Option<(String, String, bool)>,
    /// Coffres Cryptomator : fenêtre du mot de passe, verrouillages en cours
    cm_dialog: Option<CmDialog>,
    cm_tx: mpsc::Sender<CmDone>,
    cm_rx: Receiver<CmDone>,
    cm_busy: HashSet<PathBuf>,
    /// Verrouillage refusé : dossier de montage, nom du coffre, message
    cm_force: Option<(PathBuf, String, String)>,
    /// Éditeur de texte : fenêtres ouvertes, compteur, saisie en cours (les raccourcis
    /// du gestionnaire se taisent), fermeture d'Arbora à confirmer
    editors: Vec<Editor>,
    next_editor: u64,
    editor_focus: bool,
    quit_confirm: bool,
    quit_anyway: bool,
    /// Largeur des boutons à droite de la barre d'outils (mesurée à chaque image)
    toolbar_right_w: f32,
    /// Vue en colonnes : dossier de la première colonne
    col_root: PathBuf,
    /// Contenu trié des colonnes de gauche (dossiers parents du dossier affiché)
    col_cache: std::collections::HashMap<PathBuf, Vec<Entry>>,
    /// Colonnes déjà relues depuis le dernier chargement (évite de relire à chaque image)
    col_fresh: HashSet<PathBuf>,
    col_tx: mpsc::Sender<ColumnLoad>,
    col_rx: Receiver<ColumnLoad>,
    /// Nombre de colonnes à l'image précédente : une colonne de plus fait défiler à droite
    col_count: usize,
    /// Historique pour Ctrl+Z (le plus récent à la fin)
    undo: Vec<ops::Undo>,
    /// Onglets ; celui d'indice `tab` est l'état courant (current, back, …)
    tabs: Vec<Tab>,
    tab: usize,
    /// Onglets fermés, pour Ctrl+Maj+T (les 10 derniers)
    closed_tabs: Vec<Tab>,
    next_tab_id: u64,
    pick: Option<PickDialog>,
    /// Glisser-déposer interne en cours (éléments déplacés)
    dragging: Option<Vec<PathBuf>>,
    /// Glisser-déposer sorti de la fenêtre : à confier au système (Windows)
    drag_out: Option<Vec<PathBuf>>,
    /// Dossier survolé pendant un glisser-déposer
    drop_target: Option<PathBuf>,
    /// Début du rectangle de sélection (coordonnées écran) et sélection avant le lasso
    lasso: Option<(Vec2, HashSet<PathBuf>)>,
    /// Titre de fenêtre affiché (nom du dossier, comme Nautilus)
    title: String,
    /// Renommage d'un signet : chemin, nouveau nom, focus à donner
    bm_rename: Option<(PathBuf, String, bool)>,
    confirm_empty: bool,
    /// Préférences (fichier ~/.config/arbora/preferences)
    settings: Settings,
    /// Fenêtre Préférences ouverte, avec la liste des terminaux installés
    prefs_win: Option<PrefsWin>,
    /// Mise à la corbeille en attente de confirmation (préférence « confirmer »)
    confirm_trash: Option<PathBuf>,
    trash_confirmed: bool,
    /// FICHIERS_DEBUG=1 : affiche dans le terminal les images lentes à dessiner
    debug: bool,
}

/// Fenêtre « Se connecter à un serveur » : protocole, adresse et identifiants
struct ConnectDialog {
    server: network::Server,
    port: String,
    password: String,
    anonymous: bool,
    save: bool,
    remember: bool,
    /// Adresse du serveur enregistré qu'on modifie
    editing: Option<String>,
    focus: bool,
}

struct CredDialog {
    remember: bool,
    uri: String,
    user: String,
    domain: String,
    password: String,
    focus: bool,
}

/// Demandes reçues d'autres applications (« Afficher dans le dossier »)
pub enum FmCmd {
    ShowFolder(PathBuf),
    ShowItem(PathBuf),
}

pub fn default_icon_theme(d: Desktop) -> &'static str {
    match d {
        Desktop::Kde => "breeze",
        _ => "Adwaita",
    }
}

impl FileManager {
    pub fn new(
        start: PathBuf,
        select: Option<PathBuf>,
        ctx: &egui::Context,
        desktop: Desktop,
        glyphs: bool,
        fm_rx: Option<Receiver<FmCmd>>,
        csd: bool,
    ) -> Self {
        // Ctrl+plus / Ctrl+moins agrandissent les icônes de la grille (comme Nautilus),
        // pas toute l'interface comme le ferait egui par défaut
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        apply_text_size(
            ctx,
            match desktop {
                Desktop::Windows => 9.0,
                Desktop::MacOs => 10.0,
                Desktop::Kde => 10.0,
                _ => 11.0,
            },
        );
        let palette = Palette::new(desktop, ctx.style().visuals.dark_mode, theme::default_accent(desktop), None);

        // Fil des aperçus : il saute les demandes dépassées (flèches maintenues)
        let (preview_tx, jobs) = mpsc::channel::<(u64, PathBuf, usize, u32)>();
        let (done, preview_rx) = mpsc::channel();
        let c = ctx.clone();
        std::thread::spawn(move || {
            while let Ok(mut job) = jobs.recv() {
                while let Ok(newer) = jobs.try_recv() {
                    job = newer;
                }
                let p = preview::build_page(&job.1, job.2, job.3);
                if done.send((job.0, p)).is_err() {
                    break;
                }
                c.request_repaint();
            }
        });
        let (count_tx, count_rx) = mpsc::channel();
        let (col_tx, col_rx) = mpsc::channel();
        let (sp_tx, sp_rx) = mpsc::channel();
        let (cm_tx, cm_rx) = mpsc::channel();
        let (open_done_tx, open_done_rx) = mpsc::channel();
        // Coffres ouverts par une autre fenêtre ou restés ouverts après un arrêt brutal
        cryptomator::rescan();
        let mut icons = Icons::new(glyphs);
        icons.load_theme(default_icon_theme(desktop), ctx);
        // Index des étiquettes, chargé avant la lecture du premier dossier
        tags::init(dirs::data_dir().map(|d| d.join(crate::desktop::APP_DIR).join("etiquettes")));
        // Étiquettes de statut livrées avec Arbora (premier démarrage seulement), puis
        // vocabulaire personnel du fichier de règles, s'il existe
        tags::ensure_defaults(&status_tags());
        tags::load_rules(dirs::config_dir().map(|d| d.join(crate::desktop::APP_DIR).join("etiquettes-regles")));
        if let Some(t) = fs_ops::trash_files_dir() {
            let _ = fs::create_dir_all(t);
        }
        let mut s = Self {
            current: start,
            back: Vec::new(),
            forward: Vec::new(),
            entries: Vec::new(),
            selected: None,
            load_error: None,
            show_hidden: false,
            view: ViewMode::List,
            sort: SortChain::default(),
            search: String::new(),
            show_preview: true,
            quicklook: false,
            preview: None,
            new_dialog: None,
            rename: None,
            conflicts: None,
            confirm_delete: None,
            clipboard: None,
            path_edit: None,
            path_edit_focus: false,
            status: None,
            scroll_to_selected: false,
            grid_cols: 1,
            desktop,
            palette,
            applied: None,
            prefs: SystemPrefs::default(),
            prefs_rx: Some(theme::spawn_watcher(ctx.clone(), desktop)),
            icons,
            side_items: (Instant::now(), Vec::new()),
            is_default: cfg!(target_os = "linux") && desktop::is_default(),
            fm_rx,
            gs: GnomeSettings::default(),
            gs_applied: false,
            csd,
            thumbs: Thumbs::new(ctx.clone()),
            searching: false,
            search_focus: false,
            search_origin: PathBuf::new(),
            search_run: None,
            search_sent: (String::new(), search::Scope::Folder),
            search_typed: String::new(),
            search_due: None,
            ctx: ctx.clone(),
            favorites: favorites::load(),
            net_available: network::available(),
            net_rx: None,
            mount_rx: None,
            mounting: None,
            cred_dialog: None,
            server_addr: String::new(),
            servers: network::parse_servers(&fs::read_to_string(servers_path()).unwrap_or_default()),
            connect: None,
            pending_secret: None,
            preview_tx,
            pdf_px: 0,
            preview_rx,
            preview_gen: 0,
            count_tx,
            count_rx,
            dir_gen: 0,
            side_rx: None,
            side_dirty: true,
            multi: HashSet::new(),
            app_index: None,
            app_rx: if cfg!(target_os = "linux") {
                let (tx, rx) = mpsc::channel();
                let c = ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(apps::AppIndex::build(&apps::app_dirs()));
                    c.request_repaint();
                });
                Some(rx)
            } else {
                None
            },
            open_info: None,
            open_rx: None,
            open_tx: None,
            open_done_tx,
            open_done_rx,
            terminal: None,
            open_dialog: None,
            props: None,
            compress: None,
            tag_dialog: None,
            tag_mgr: None,
            tag_job: None,
            suggest_job: None,
            suggest_review: None,
            tag_side: (0, Vec::new()),
            tasks: Vec::new(),
            archive_ask: None,
            jobs: Vec::new(),
            loading: None,
            load_gen: 0,
            watch: {
                let c = ctx.clone();
                crate::watch::DirWatch::spawn(move || c.request_repaint(), |p| {
                    network::gvfs_root().map_or(false, |g| p.starts_with(g))
                })
            },
            loaded_mtime: None,
            soft_reload: false,
            keep_preview: false,
            pending_select: None,
            about: false,
            zoom_acc: 1.0,
            sp_drives: sharepoint::load(),
            sp_dialog: None,
            sp_tx,
            sp_rx,
            sp_busy: HashSet::new(),
            sp_delete: None,
            sp_force: None,
            cm_dialog: None,
            cm_tx,
            cm_rx,
            cm_busy: HashSet::new(),
            cm_force: None,
            editors: Vec::new(),
            next_editor: 0,
            editor_focus: false,
            quit_confirm: false,
            quit_anyway: false,
            toolbar_right_w: 0.0,
            col_root: PathBuf::new(),
            col_cache: std::collections::HashMap::new(),
            col_fresh: HashSet::new(),
            col_tx,
            col_rx,
            col_count: 0,
            undo: Vec::new(),
            tabs: Vec::new(),
            tab: 0,
            closed_tabs: Vec::new(),
            next_tab_id: 0,
            pick: None,
            dragging: None,
            drag_out: None,
            drop_target: None,
            lasso: None,
            title: String::new(),
            bm_rename: None,
            confirm_empty: false,
            settings: Settings::load(&settings_path()),
            prefs_win: None,
            confirm_trash: None,
            trash_confirmed: false,
            debug: std::env::var_os("FICHIERS_DEBUG").is_some(),
        };
        // Ordre des noms (GNOME Fichiers ou Explorateur de Windows), avant le premier tri
        crate::natural::set_windows_order(s.settings.windows_names());
        crate::sorting::set_dirs_by_name(s.settings.dirs_by_name);
        s.show_preview = s.settings.show_preview;
        if let Some(c) = SortChain::parse(&s.settings.sort) {
            s.sort = c;
        }
        s.terminal = apps::terminal_for(&s.settings.terminal, &s.settings.terminal_cmd);
        s.reload();
        s.tabs = vec![s.snapshot()];
        s.restore_tabs();
        if let Some(p) = select {
            s.select_if_present(p);
        }
        s
    }

    // -----------------------------------------------------------------------
    // État et navigation
    // -----------------------------------------------------------------------

    fn is_virtual(&self) -> bool {
        self.current == recent_path()
            || self.current == starred_path()
            || self.current == network_path()
            || tags::is_tag_path(&self.current)
            || search::is_search_path(&self.current)
    }

    /// Connexion à un partage réseau, dans un fil séparé (gio peut attendre le serveur)
    fn start_mount(&mut self, uri: String, cred: Option<network::Credentials>) {
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        self.mounting = Some(uri.clone());
        std::thread::spawn(move || {
            let r = network::mount(&uri, cred.as_ref());
            let _ = tx.send((uri, r));
            ctx.request_repaint();
        });
        self.mount_rx = Some(rx);
    }

    /// Connexion à un serveur enregistré : mot de passe lu dans le trousseau (dans le
    /// fil de connexion), sinon gio répond qu'il en faut un et la fenêtre le demande
    fn start_mount_saved(&mut self, s: network::Server) {
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        let uri = s.uri();
        self.mounting = Some(s.display());
        std::thread::spawn(move || {
            let cred = network::lookup_password(&uri, &s.user).map(|password| network::Credentials {
                user: s.user.clone(),
                domain: s.domain.clone(),
                password,
            });
            let r = network::mount(&uri, cred.as_ref());
            let _ = tx.send((uri, r));
            ctx.request_repaint();
        });
        self.mount_rx = Some(rx);
    }

    fn save_servers(&self) {
        if let Some(d) = servers_path().parent() {
            let _ = fs::create_dir_all(d);
        }
        if let Err(e) = fs::write(servers_path(), network::servers_text(&self.servers)) {
            eprintln!("Serveurs non enregistrés : {e}");
        }
    }

    fn reload(&mut self) {
        let t = Instant::now();
        self.reload_inner();
        if self.debug {
            eprintln!("[fichiers] lecture de {} : {:?}", self.current.display(), t.elapsed());
        }
    }

    fn reload_inner(&mut self) {
        // Une lecture lente encore en cours est abandonnée
        self.loading = None;
        self.load_gen += 1;
        let soft = std::mem::take(&mut self.soft_reload);
        // Les colonnes de gauche seront relues (sans effacer l'ancien contenu)
        self.col_fresh.clear();
        self.sync_col_root();
        if matches_virtual(&self.current) {
            self.watch.set(None);
        }
        if search::is_search_path(&self.current) {
            // Résultats de recherche : relus (renommés, supprimés, étiquetés), sans
            // relancer la recherche
            let old = std::mem::take(&mut self.entries);
            self.entries = old.iter().filter_map(|e| fs_ops::entry_for(&e.path)).collect();
            self.load_error = None;
            self.sort_entries();
            self.refresh_preview();
            return;
        }
        if let Some(name) = tags::tag_of_path(&self.current) {
            // Tout ce qui porte l'étiquette, d'après l'index ; chaque élément est relu,
            // ceux qui ne l'ont plus sont écartés
            self.entries = tags::find(&name)
                .iter()
                .filter_map(|p| {
                    let e = fs_ops::entry_for(p);
                    if e.is_none() {
                        tags::forget_known(p);
                    }
                    e
                })
                .filter(|e| e.tags.iter().any(|t| tags::matches(t, &name)))
                .collect();
            self.load_error = None;
            self.sort_entries();
            self.refresh_preview();
            return;
        }
        if self.current == starred_path() {
            self.entries = self.favorites.iter().filter_map(|p| fs_ops::entry_for(p)).collect();
            self.load_error = None;
            self.sort_entries();
            self.refresh_preview();
            return;
        }
        if self.current == network_path() {
            // Partages déjà connectés tout de suite, ordinateurs découverts ensuite
            self.entries = network::mounted()
                .into_iter()
                .filter_map(|(label, p)| {
                    fs_ops::entry_for(&p).map(|mut e| {
                        e.key = crate::natural::sort_key(&label);
                        e.name = label;
                        e
                    })
                })
                .collect();
            // Disques SharePoint : le dossier s'il est monté, sinon un élément à ouvrir
            let mounted = if self.sp_drives.is_empty() { Vec::new() } else { sharepoint::mounted_paths() };
            for d in &self.sp_drives {
                let entry = if sharepoint::is_mounted_in(&mounted, &d.mount_point) { fs_ops::entry_for(&d.mount_point) } else { None };
                let mut e = entry.unwrap_or_else(|| Entry {
                    path: d.uri(),
                    key: String::new(),
                    name: String::new(),
                    is_dir: true,
                    hidden: false,
                    is_symlink: false,
                    size: 0,
                    child_count: None,
                    modified: None,
                    kind: FileKind::Folder,
                    tags: Vec::new(),
                });
                e.key = crate::natural::sort_key(&d.name);
                e.name = d.name.clone();
                self.entries.push(e);
            }
            // Serveurs enregistrés, puis ordinateurs découverts
            for s in &self.servers {
                let name = s.display();
                self.entries.push(Entry {
                    path: PathBuf::from(s.uri()),
                    key: crate::natural::sort_key(&name),
                    name,
                    is_dir: true,
                    hidden: false,
                    is_symlink: false,
                    size: 0,
                    child_count: None,
                    modified: None,
                    kind: FileKind::Folder,
                    tags: Vec::new(),
                });
            }
            self.load_error = None;
            let (tx, rx) = mpsc::channel();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(network::discover());
                ctx.request_repaint();
            });
            self.net_rx = Some(rx);
            self.refresh_preview();
            return;
        }
        if self.current == recent_path() {
            let file = desktop::data_home().map(|d| d.join("recently-used.xbel"));
            let list = file
                .and_then(|f| fs::read_to_string(f).ok())
                .map(|t| gnome::parse_recent(&t))
                .unwrap_or_default();
            self.entries = list.iter().filter_map(|p| fs_ops::entry_for(p)).filter(|e| !e.is_dir).take(300).collect();
            self.load_error = None;
            self.refresh_preview();
            return;
        }
        // Lecture dans un fil séparé. Un dossier local répond en quelques millisecondes :
        // on l'attend, et tout se passe comme une lecture directe. Un dossier lent
        // (réseau, dossier synchronisé) ne bloque plus la fenêtre : il arrive plus tard.
        let (gen, dir, hidden, ctx) = (self.load_gen, self.current.clone(), self.show_hidden, self.ctx.clone());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            // Date lue avant le contenu : un changement pendant la lecture sera vu
            let mtime = fs::metadata(&dir).and_then(|m| m.modified()).ok();
            let r = fs_ops::read_dir(&dir, hidden).map_err(|e| e.to_string());
            let _ = tx.send((gen, mtime, r));
            ctx.request_repaint();
        });
        match rx.recv_timeout(Duration::from_millis(60)) {
            Ok((_, mtime, r)) => {
                self.loading = None;
                self.loaded_mtime = mtime;
                self.finish_load(r);
            }
            Err(_) => {
                // Relecture automatique : on garde l'ancien contenu jusqu'à la nouvelle
                if !soft {
                    self.entries.clear();
                }
                self.load_error = None;
                self.loading = Some(rx);
            }
        }
    }

    /// Fin de la lecture d'un dossier : tri, comptages, sélection, aperçu
    fn finish_load(&mut self, r: Result<Vec<Entry>, String>) {
        match r {
            Ok(v) => {
                self.entries = v;
                self.load_error = None;
            }
            Err(e) => {
                self.entries.clear();
                self.load_error = Some(tf!("Impossible d'ouvrir ce dossier.\n{}", e));
            }
        }
        self.sort_entries();
        self.count_children();
        self.watch.set(if self.load_error.is_none() { Some(self.current.clone()) } else { None });
        let present: HashSet<PathBuf> = self.entries.iter().map(|e| e.path.clone()).collect();
        self.multi.retain(|p| present.contains(p));
        if let Some(sel) = &self.selected {
            if !self.entries.iter().any(|e| &e.path == sel) {
                self.selected = None;
            }
        }
        // Dossier lu après coup : la sélection demandée à l'ouverture est faite maintenant
        match self.pending_select.take() {
            Some(PendingSelect::Path(p)) if self.entries.iter().any(|e| e.path == p) => {
                self.selected = Some(p);
                self.scroll_to_selected = true;
            }
            Some(PendingSelect::First) => {
                self.selected = self.visible().first().map(|&i| self.entries[i].path.clone());
                self.scroll_to_selected = true;
            }
            _ => {}
        }
        // Après une relecture automatique, l'aperçu du fichier sélectionné est gardé
        // (inutile de redessiner un PDF parce qu'un autre fichier est apparu)
        let kept = self.keep_preview
            && self.selected.is_some()
            && self.preview.as_ref().map(|p| &p.path) == self.selected.as_ref();
        self.keep_preview = false;
        if !kept {
            self.refresh_preview();
        }
    }

    fn sort_entries(&mut self) {
        sort_list(&mut self.entries, &self.sort, self.gs.dirs_first);
    }

    /// Nouveau tri : appliqué, puis gardé dans les préférences
    fn set_sort(&mut self, f: impl FnOnce(&mut SortChain)) {
        f(&mut self.sort);
        self.sort_entries();
        for v in self.col_cache.values_mut() {
            sort_list(v, &self.sort, self.gs.dirs_first);
        }
        self.settings.sort = self.sort.to_text();
        self.save_settings();
    }

    fn refresh_preview(&mut self) {
        self.request_preview(0);
    }

    /// Demande l'aperçu au fil de travail ; l'ancien reste affiché en attendant
    fn request_preview(&mut self, page: usize) {
        let target = self.selected.clone().unwrap_or_else(|| self.current.clone());
        if page == 0 {
            self.request_open_info(target.clone());
        }
        self.preview_gen += 1;
        let px = if self.pdf_px > 0 { self.pdf_px } else { (420.0 * self.ctx.pixels_per_point()) as u32 };
        let _ = self.preview_tx.send((self.preview_gen, target, page, px));
    }

    /// Lance le comptage des éléments des sous-dossiers
    fn count_children(&mut self) {
        self.dir_gen += 1;
        let gen = self.dir_gen;
        let hidden = self.show_hidden;
        let dirs: Vec<PathBuf> = self.entries.iter().filter(|e| e.is_dir).map(|e| e.path.clone()).collect();
        if dirs.is_empty() {
            return;
        }
        let tx = self.count_tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let counts = dirs.into_iter().map(|d| {
                let n = fs_ops::count_children(&d, hidden);
                (d, n)
            });
            let _ = tx.send((gen, counts.collect()));
            ctx.request_repaint();
        });
    }


    /// Applications pour le fichier sélectionné, cherchées en arrière-plan
    #[cfg_attr(target_os = "windows", allow(unreachable_code))]
    fn request_open_info(&mut self, target: PathBuf) {
        // Windows : seule l'application choisie dans Arbora est connue (pour le menu)
        #[cfg(target_os = "windows")]
        {
            self.open_info = winassoc::get(&target).map(|a| {
                let info = apps::OpenWith { mime: winassoc::ext_of(&target), default: Some(win_app_info(&a)), others: Vec::new() };
                (target.clone(), info)
            });
            return;
        }
        let Some(index) = self.app_index.clone() else { return };
        if target == self.current || target.to_string_lossy().contains("://") || target.is_dir() {
            return;
        }
        // Un seul fil, qui ne traite que la dernière demande : flèches maintenues,
        // pas un processus « gio » par fichier survolé
        if self.open_tx.is_none() {
            let (tx, jobs) = mpsc::channel::<(Arc<apps::AppIndex>, PathBuf)>();
            let (done, rx) = mpsc::channel();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                while let Ok(mut job) = jobs.recv() {
                    while let Ok(newer) = jobs.try_recv() {
                        job = newer;
                    }
                    let (index, target) = job;
                    let mime = apps::content_type(&target);
                    let info = apps::open_with(&index, &mime, &apps::read_mimeapps());
                    if done.send((target, info)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            });
            self.open_tx = Some(tx);
            self.open_rx = Some(rx);
        }
        if let Some(tx) = &self.open_tx {
            let _ = tx.send((index, target));
        }
    }

    fn open_with_dialog(&mut self, p: PathBuf) {
        self.open_with_dialog_ex(p, None, false);
    }

    /// Boîte « Ouvrir avec ». `note` : pourquoi elle s'ouvre d'elle-même ; `always` :
    /// case « Toujours utiliser » déjà cochée (aucune application n'était définie)
    fn open_with_dialog_ex(&mut self, p: PathBuf, note: Option<String>, always: bool) {
        #[cfg(target_os = "windows")]
        {
            self.open_with_dialog_win(p, note, always);
            return;
        }
        #[allow(unreachable_code)]
        {
            let Some(index) = self.app_index.clone() else {
                self.error(t!("Liste des applications en cours de chargement, réessayez dans un instant"));
                return;
            };
            let files = if p == self.current { vec![p.clone()] } else { self.targets(&p) };
            let mime = apps::content_type(&p);
            let ow = apps::open_with(&index, &mime, &apps::read_mimeapps());
            let mut recommended: Vec<apps::AppInfo> = ow.default.iter().cloned().collect();
            recommended.extend(ow.others.iter().cloned());
            let others: Vec<apps::AppInfo> =
                index.visible().into_iter().filter(|a| !recommended.iter().any(|r| r.id == a.id)).collect();
            let mut recommended = recommended;
            let mut current = ow.default.map(|a| a.id);
            if files.iter().any(|f| editor_ui::editable(f)) {
                recommended.push(arbora_editor_app());
                if self.settings.text_editor == "arbora" {
                    current = Some(ARBORA_EDITOR.into());
                }
            }
            let chosen = recommended.first().map(|a| a.id.clone());
            self.open_dialog = Some(OpenDialog {
                files,
                mime,
                recommended,
                others,
                chosen,
                always,
                filter: String::new(),
                win: false,
                loading: None,
                browse: None,
                note,
                current,
                all_loading: None,
                all_shown: true,
                custom: None,
            });
        }
    }

    /// Windows : boîte « Ouvrir avec » d'Arbora. La boîte de Windows
    /// (OpenAs_RunDLL) ne retient pas le choix quand un autre programme l'ouvre, et
    /// Windows interdit de changer son application par défaut : le choix « Toujours »
    /// est donc gardé par Arbora (winassoc).
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn open_with_dialog_win(&mut self, p: PathBuf, note: Option<String>, always: bool) {
        let files = if p == self.current { vec![p.clone()] } else { self.targets(&p) };
        let ext = winassoc::ext_of(&p);
        let (tx, rx) = mpsc::channel();
        let (e, ctx) = (ext.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(winassoc::candidates(&e));
            ctx.request_repaint();
        });
        let mut recommended: Vec<apps::AppInfo> = winassoc::get(&p).iter().map(win_app_info).collect();
        let mut current = recommended.first().map(|a| a.id.clone()).or_else(|| Some(WIN_DEFAULT.to_string()));
        if files.iter().any(|f| editor_ui::editable(f)) {
            recommended.push(arbora_editor_app());
            if self.settings.text_editor == "arbora" {
                current = Some(ARBORA_EDITOR.into());
            }
        }
        recommended.push(apps::AppInfo {
            id: WIN_DEFAULT.into(),
            name: t!("Application par défaut de Windows").into(),
            icon: None,
            path: PathBuf::new(),
        });
        let chosen = recommended.first().map(|a| a.id.clone());
        self.open_dialog = Some(OpenDialog {
            files,
            mime: ext,
            recommended,
            others: Vec::new(),
            chosen,
            always,
            filter: String::new(),
            win: true,
            loading: Some(rx),
            browse: None,
            note,
            current,
            all_loading: None,
            all_shown: false,
            custom: None,
        });
    }

    /// Ouvre un fichier avec son application : celle choisie dans Arbora (Windows),
    /// sinon celle du système
    fn open_file(&mut self, p: &Path) {
        // Préférence « Fichiers texte : éditeur d'Arbora »
        if self.settings.text_editor == "arbora" && editor_ui::editable(p) {
            self.open_editor(p);
            return;
        }
        #[cfg(target_os = "windows")]
        {
            if let Some(a) = winassoc::get(p) {
                if let Err(e) = winassoc::launch(&a, &[p.to_path_buf()]) {
                    self.error(tf!("Impossible de lancer {} : {}", a.name, e));
                }
                return;
            }
            // Comme un double clic dans l'Explorateur ; sans application associée,
            // Arbora propose d'en choisir une et de la retenir
            match fs_ops::open_default(p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
                    let note = tf!("Aucune application n'ouvre encore les fichiers {}. Choisissez-en une.", winassoc::ext_of(p));
                    self.open_with_dialog_ex(p.to_path_buf(), Some(note), true);
                }
                Err(e) => self.error(tf!("Impossible d'ouvrir « {} » : {}", name_of(p), e)),
            }
            return;
        }
        // Linux : application par défaut de GNOME, lancée et vérifiée dans un fil ;
        // le résultat revient par `poll_open_done`
        #[allow(unreachable_code)]
        {
            let (file, index, tx, ctx) = (p.to_path_buf(), self.app_index.clone(), self.open_done_tx.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let r = apps::open_checked(index.as_deref(), &file);
                let _ = tx.send(OpenDone::Default(file, r));
                ctx.request_repaint();
            });
        }
    }

    /// Fin des ouvertures : en cas d'échec ou sans application, la boîte « Ouvrir
    /// avec » s'ouvre pour choisir (et retenir) une application
    fn poll_open_done(&mut self) {
        while let Ok(done) = self.open_done_rx.try_recv() {
            match done {
                OpenDone::Default(_, Ok(())) | OpenDone::App(_, Ok(())) => {}
                OpenDone::Default(p, Err(apps::OpenError::NoApp(mime))) => {
                    let note = tf!("Aucune application n'ouvre encore ce type de fichier ({}). Choisissez-en une.", mime);
                    self.open_with_dialog_ex(p, Some(note), true);
                }
                OpenDone::Default(p, Err(apps::OpenError::Failed(e))) => {
                    let note = tf!("L'application par défaut n'a pas démarré : {}", e);
                    self.open_with_dialog_ex(p, Some(note), false);
                }
                OpenDone::App(name, Err(e)) => self.error(tf!("Impossible de lancer {} : {}", name, e)),
            }
        }
    }

    fn open_props(&mut self, p: PathBuf) {
        let entry = fs_ops::entry_for(&p);
        let meta = fs::metadata(&p).ok();
        #[cfg(unix)]
        let mode = meta.as_ref().map(|m| {
            use std::os::unix::fs::PermissionsExt;
            m.permissions().mode()
        });
        #[cfg(not(unix))]
        let mode = None;
        let stats_rx = if p.is_dir() {
            let (tx, rx) = mpsc::channel();
            let (q, ctx) = (p.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(fs_ops::dir_stats(&q));
                ctx.request_repaint();
            });
            Some(rx)
        } else {
            None
        };
        self.props = Some(PropsDialog {
            mime: if cfg!(target_os = "linux") { apps::content_type(&p) } else { apps::mime_from_extension(&p) },
            accessed: meta.as_ref().and_then(|m| m.accessed().ok()),
            created: meta.as_ref().and_then(|m| m.created().ok()),
            path: p,
            entry,
            stats: None,
            stats_rx,
            mode,
        });
    }

    fn open_with_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.open_dialog.take() else { return };
        // Windows : applications du registre et programme choisi à la main
        if let Some((rec, oth)) = d.loading.as_ref().and_then(|rx| rx.try_recv().ok()) {
            d.loading = None;
            for a in rec.iter().map(win_app_info) {
                if !d.recommended.iter().any(|r| r.id == a.id || r.name == a.name) {
                    // avant « Application par défaut de Windows », toujours en dernier
                    let at = d.recommended.len().saturating_sub(1);
                    d.recommended.insert(at, a);
                }
            }
            for a in oth.iter().map(win_app_info) {
                if !d.recommended.iter().chain(d.others.iter()).any(|r| r.id == a.id || r.name == a.name) {
                    d.others.push(a);
                }
            }
        }
        // Windows : toutes les applications du registre (bouton « Afficher toutes… »)
        if let Some(all) = d.all_loading.as_ref().and_then(|rx| rx.try_recv().ok()) {
            d.all_loading = None;
            d.all_shown = true;
            for a in all.iter().map(win_app_info) {
                if !d.recommended.iter().chain(d.others.iter()).any(|r| r.id == a.id || r.name == a.name) {
                    d.others.push(a);
                }
            }
            d.others.sort_by_key(|a| a.name.to_lowercase());
        }
        if let Some(r) = d.browse.as_ref().and_then(|rx| rx.try_recv().ok()) {
            d.browse = None;
            if let Some(exe) = r {
                let a = win_app_info(&winassoc::from_exe(&exe));
                d.others.retain(|o| o.id != a.id);
                if !d.recommended.iter().any(|o| o.id == a.id) {
                    d.recommended.insert(0, a.clone());
                }
                d.chosen = Some(a.id);
            }
        }
        let mut open = true;
        let mut go = false;
        let mut cancel = false;
        let mut browse = false;
        let mut system = false;
        let mut show_all = false;
        let icons = &self.icons;
        let title = if d.files.len() == 1 { format!("« {} »", name_of(&d.files[0])) } else { tf!("{} fichiers", d.files.len()) };
        egui::Window::new(t!("Ouvrir avec"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(420.0);
                if let Some(note) = &d.note {
                    ui.label(RichText::new(note.as_str()).color(ui.visuals().warn_fg_color));
                    ui.add_space(4.0);
                }
                ui.label(tf!("Choisissez une application pour ouvrir {}", title));
                ui.add_space(6.0);
                ui.add(egui::TextEdit::singleline(&mut d.filter).hint_text(t!("Rechercher une application")).desired_width(f32::INFINITY));
                ui.add_space(6.0);
                let f = d.filter.to_lowercase();
                egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                    for (title, list) in [(t!("Applications recommandées"), &d.recommended), (t!("Autres applications"), &d.others)] {
                        let items: Vec<&apps::AppInfo> = list.iter().filter(|a| f.is_empty() || a.name.to_lowercase().contains(&f)).collect();
                        if items.is_empty() {
                            continue;
                        }
                        ui.add_space(4.0);
                        ui.label(RichText::new(title).weak());
                        for a in items {
                            let sel = d.chosen.as_deref() == Some(a.id.as_str());
                            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                            if sel {
                                ui.painter().rect_filled(rect, 6.0, ui.visuals().selection.bg_fill);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(rect, 6.0, ui.visuals().widgets.hovered.weak_bg_fill);
                            }
                            let ir = Rect::from_center_size(pos2(rect.left() + 22.0, rect.center().y), vec2(28.0, 28.0));
                            if let Some(uri) = icons.app_icon(a.icon.as_deref()) {
                                icons.paint_uri(ui, &uri, ir, Color32::WHITE);
                            }
                            let name_rect = ui.painter().text(
                                pos2(rect.left() + 46.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                &a.name,
                                FontId::proportional(body_size(ui)),
                                ui.visuals().text_color(),
                            );
                            // Application utilisée aujourd'hui au double clic
                            if d.current.as_deref() == Some(a.id.as_str()) {
                                ui.painter().text(
                                    pos2(name_rect.right() + 8.0, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    t!("par défaut"),
                                    FontId::proportional(body_size(ui) * 0.85),
                                    ui.visuals().weak_text_color(),
                                );
                            }
                            if resp.clicked() {
                                d.chosen = Some(a.id.clone());
                                d.custom = None;
                            }
                            if resp.double_clicked() {
                                go = true;
                            }
                        }
                    }
                });
                if d.loading.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(t!("Recherche des applications…")).weak());
                    });
                }
                if d.win {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(d.browse.is_none(), egui::Button::new(t!("Parcourir…"))).clicked() {
                            browse = true;
                        }
                        if d.files.len() == 1 && ui.button(t!("Autres applications de Windows…")).clicked() {
                            system = true;
                        }
                    });
                    if !d.all_shown {
                        ui.horizontal(|ui| {
                            if d.all_loading.is_some() {
                                ui.spinner();
                                ui.label(RichText::new(t!("Recherche des applications…")).weak());
                            } else if ui.button(t!("Afficher toutes les applications")).clicked() {
                                show_all = true;
                            }
                        });
                    }
                }
                // Linux : n'importe quelle commande (« libreoffice --writer », un script…)
                if !d.win {
                    ui.add_space(4.0);
                    match d.custom.as_mut() {
                        None => {
                            if ui.button(t!("Autre commande…")).clicked() {
                                d.custom = Some(String::new());
                                d.chosen = None;
                            }
                        }
                        Some(cmd) => {
                            ui.label(RichText::new(t!("Commande (le fichier est ajouté à la fin)")).weak());
                            let r = ui.add(egui::TextEdit::singleline(cmd).hint_text("gnome-text-editor").desired_width(f32::INFINITY));
                            if r.changed() {
                                d.chosen = None;
                            }
                            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !cmd.trim().is_empty() {
                                go = true;
                            }
                        }
                    }
                }
                ui.add_space(6.0);
                if d.files.len() == 1 && !d.files[0].is_dir() && !(d.win && d.mime.is_empty()) {
                    let label = if d.win {
                        t!("Toujours utiliser dans Arbora pour ce type de fichier")
                    } else {
                        t!("Toujours utiliser pour ce type de fichier")
                    };
                    ui.checkbox(&mut d.always, label);
                }
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let custom_ok = d.custom.as_deref().is_some_and(|c| !c.trim().is_empty());
                    if ui.add_enabled(d.chosen.is_some() || custom_ok, egui::Button::new(t!("Ouvrir"))).clicked() {
                        go = true;
                    }
                    if ui.button(t!("Annuler")).clicked() {
                        cancel = true;
                    }
                });
            });
        if browse {
            let (tx, rx) = mpsc::channel();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(winassoc::browse_exe(t!("Choisir un programme")));
                ctx.request_repaint();
            });
            d.browse = Some(rx);
        }
        if system {
            winassoc::system_dialog(&d.files[0]);
            return;
        }
        if show_all {
            let (tx, rx) = mpsc::channel();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(winassoc::all_apps());
                ctx.request_repaint();
            });
            d.all_loading = Some(rx);
        }
        // Éditeur d'Arbora choisi : ouvert ici ; « Toujours » en fait le réglage du double clic
        if go && d.chosen.as_deref() == Some(ARBORA_EDITOR) {
            for f in d.files.iter().filter(|f| editor_ui::editable(f)) {
                self.open_editor(f);
            }
            if d.always {
                self.settings.text_editor = "arbora".into();
                self.save_settings();
                self.info(t!("Les fichiers texte s'ouvriront désormais dans l'éditeur d'Arbora"));
            }
            return;
        }
        // Une autre application retenue pour un fichier texte : le double clic l'utilise
        if go && d.always && self.settings.text_editor == "arbora" && d.files.iter().any(|f| editor_ui::editable(f)) {
            self.settings.text_editor = "systeme".into();
            self.save_settings();
        }
        if go && d.win {
            let app = d.recommended.iter().chain(d.others.iter()).find(|a| Some(&a.id) == d.chosen.as_ref()).cloned();
            if let Some(app) = app {
                self.win_open_chosen(&d, &app);
            }
        } else if go {
            let mut app = d.recommended.iter().chain(d.others.iter()).find(|a| Some(&a.id) == d.chosen.as_ref()).cloned();
            // Commande saisie : un raccourci personnel est créé pour elle
            if app.is_none() {
                if let Some(cmd) = d.custom.as_deref().filter(|c| !c.trim().is_empty()) {
                    match apps::custom_app(cmd, &d.mime) {
                        Ok(a) => app = Some(a),
                        Err(e) => self.error(tf!("Réglage non enregistré : {}", e)),
                    }
                }
            }
            if let Some(app) = app {
                // Lancement vérifié dans un fil : la fenêtre ne se fige pas
                let (a, files, tx, ctx) = (app.clone(), d.files.clone(), self.open_done_tx.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let r = apps::launch(&a, &files);
                    let _ = tx.send(OpenDone::App(a.name.clone(), r));
                    ctx.request_repaint();
                });
                if d.always {
                    match apps::set_default(&d.mime, &app.id) {
                        Ok(()) => self.info(tf!("{} ouvrira désormais ce type de fichier", app.name)),
                        Err(e) => self.error(tf!("Réglage non enregistré : {}", e)),
                    }
                    if let Some(t) = self.selected.clone() {
                        self.request_open_info(t);
                    }
                }
            }
        } else if open && !cancel {
            self.open_dialog = Some(d);
        }
    }

    /// Windows : lance l'application choisie et retient le choix si demandé
    fn win_open_chosen(&mut self, d: &OpenDialog, app: &apps::AppInfo) {
        let wa = winassoc::WinApp { name: app.name.clone(), command: app.id.clone() };
        if app.id == WIN_DEFAULT {
            for f in &d.files {
                if let Err(e) = fs_ops::open_default(f) {
                    self.error(tf!("Impossible d'ouvrir « {} » : {}", name_of(f), e));
                }
            }
        } else if let Err(e) = winassoc::launch(&wa, &d.files) {
            self.error(tf!("Impossible de lancer {} : {}", app.name, e));
        }
        if d.always {
            let saved = if app.id == WIN_DEFAULT { winassoc::set(&d.mime, None) } else { winassoc::set(&d.mime, Some(&wa)) };
            match saved {
                Ok(()) if app.id == WIN_DEFAULT => self.info(tf!("Les fichiers {} s'ouvriront avec l'application de Windows", d.mime)),
                Ok(()) => self.info(tf!("{} ouvrira désormais ce type de fichier", app.name)),
                Err(e) => self.error(tf!("Réglage non enregistré : {}", e)),
            }
            if let Some(t) = self.selected.clone() {
                self.request_open_info(t);
            }
        }
    }

    fn props_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.props.take() else { return };
        if let Some(rx) = &d.stats_rx {
            if let Ok(s) = rx.try_recv() {
                d.stats = Some(s);
                d.stats_rx = None;
            }
        }
        let mut open = true;
        let mut new_mode = None;
        let icons = &self.icons;
        let gs = &self.gs;
        egui::Window::new(t!("Propriétés"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(400.0);
                let kind = d.entry.as_ref().map(|e| e.kind).unwrap_or(FileKind::Folder);
                ui.vertical_centered(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(96.0, 96.0), Sense::hover());
                    let uri = icons.file_uri(&d.path, kind);
                    icons.paint_entry(ui, r, &d.path, kind, uri.as_deref(), Color32::WHITE);
                    ui.add_space(6.0);
                    ui.label(RichText::new(name_of(&d.path)).size(body_size(ui) * 1.2).strong());
                    ui.label(RichText::new(kind.label()).weak());
                });
                ui.add_space(10.0);
                egui::Grid::new("proprietes").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                    let mut row = |k: &str, v: String| {
                        ui.label(RichText::new(k).weak());
                        ui.add(egui::Label::new(v).wrap());
                        ui.end_row();
                    };
                    match (&d.entry, d.path.is_dir()) {
                        (_, true) => row(
                            t!("Contenu"),
                            match d.stats {
                                Some((f, dirs, b)) => tf!("{} éléments, totalisant {}", f + dirs, fs_ops::human_size(b)),
                                None => t!("Calcul en cours…").to_string(),
                            },
                        ),
                        (Some(e), false) => row(t!("Taille"), tf!("{} ({} octets)", fs_ops::human_size(e.size), e.size)),
                        _ => {}
                    }
                    row(t!("Type"), d.mime.clone());
                    row(t!("Emplacement"), d.path.parent().map(|p| p.display().to_string()).unwrap_or_default());
                    let modified = d.entry.as_ref().and_then(|e| e.modified);
                    row(t!("Modifié"), fs_ops::format_time_gnome(modified, gs.clock_24h, true));
                    if d.accessed.is_some() {
                        row(t!("Consulté"), fs_ops::format_time_gnome(d.accessed, gs.clock_24h, true));
                    }
                    if d.created.is_some() {
                        row(t!("Créé"), fs_ops::format_time_gnome(d.created, gs.clock_24h, true));
                    }
                    if let Some(m) = d.mode {
                        let who = |bits: u32| match (bits & 4 != 0, bits & 2 != 0) {
                            (true, true) => t!("Lecture et écriture"),
                            (true, false) => t!("Lecture seule"),
                            (false, true) => t!("Écriture seule"),
                            _ => t!("Aucun accès"),
                        };
                        row(t!("Propriétaire"), who((m >> 6) & 7).to_string());
                        row(t!("Groupe"), who((m >> 3) & 7).to_string());
                        row(t!("Autres"), who(m & 7).to_string());
                    }
                });
                if let Some(m) = d.mode {
                    if !d.path.is_dir() {
                        ui.add_space(8.0);
                        let mut exec = m & 0o111 != 0;
                        if ui.checkbox(&mut exec, t!("Exécutable comme un programme")).changed() {
                            new_mode = Some(if exec { m | ((m & 0o444) >> 2) } else { m & !0o111 });
                        }
                    }
                }
            });
        #[cfg(unix)]
        if let Some(m) = new_mode {
            use std::os::unix::fs::PermissionsExt;
            match fs::set_permissions(&d.path, fs::Permissions::from_mode(m)) {
                Ok(()) => d.mode = Some(m),
                Err(e) => self.error(tf!("Impossible de changer les droits : {}", e)),
            }
        }
        #[cfg(not(unix))]
        let _ = new_mode;
        if open {
            self.props = Some(d);
        }
    }

    /// Lance un travail d'archive dans un fil ; le résultat arrive dans `poll_tasks`
    fn spawn_task(&mut self, label: String, fail: &'static str, work: impl FnOnce() -> Result<PathBuf, String> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let c = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            c.request_repaint();
        });
        self.tasks.push(BgTask { label, fail, rx });
    }

    fn start_compress(&mut self, paths: Vec<PathBuf>, name: &str, format: archive::Format) {
        if paths.is_empty() {
            return;
        }
        let ext = format.ext();
        let base = name.trim();
        let base = base.strip_suffix(ext).unwrap_or(base);
        let file = format!("{base}{ext}");
        let parent = paths.first().and_then(|p| p.parent()).map(Path::to_path_buf).unwrap_or_else(|| self.current.clone());
        let dest = fs_ops::unique_path(&parent, &file);
        let label = tf!("Compression de « {} »", short_middle(&name_of(&dest), 36));
        self.spawn_task(label, t!("Compression impossible"), move || archive::compress(&paths, &dest, format).map(|_| dest));
    }

    /// Compressions et extractions terminées : rechargement, sélection, Ctrl+Z possible
    fn poll_tasks(&mut self) {
        let mut done = Vec::new();
        self.tasks.retain(|t| match t.rx.try_recv() {
            Ok(r) => {
                done.push((t.fail, r));
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        for (fail, r) in done {
            match r {
                Ok(p) => {
                    self.push_undo(ops::Undo::Created(p.clone()));
                    if p.parent() == Some(self.current.as_path()) {
                        self.reload();
                        self.select_if_present(p.clone());
                        self.scroll_to_selected = true;
                    }
                    self.info(tf!("« {} » créé", name_of(&p)));
                }
                Err(e) => {
                    self.error(format!("{fail} : {e}"));
                }
            }
        }
    }

    /// Étiquettes changées : les pastilles et la vue par étiquette sont relues
    fn after_tags_change(&mut self) {
        self.soft_reload = true;
        self.reload();
    }

    /// Dialogue « Étiquettes » : une case par étiquette connue (cochée si tous les
    /// éléments l'ont, à moitié si certains seulement), et une ligne pour en créer une
    fn tags_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.tag_dialog.take() else { return };
        let heading = if d.paths.len() == 1 {
            tf!("Étiquettes de « {} »", short_middle(&name_of(&d.paths[0]), 36))
        } else {
            tf!("Étiquettes de {} éléments", d.paths.len())
        };
        let mut add = false;
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "etiquettes",
                heading: &heading,
                body: "",
                buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Appliquer"), dialog::Look::Suggested)],
                cancel: 0,
                default: Some(1),
            },
            |ui| {
                if d.rows.is_empty() {
                    ui.label(RichText::new(t!("Aucune étiquette pour l'instant. Créez la première ci-dessous.")).weak());
                }
                egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                    for r in &mut d.rows {
                        ui.horizontal(|ui| {
                            let mut on = r.now == 2;
                            let cb = ui.add(egui::Checkbox::new(&mut on, "").indeterminate(r.now == 1));
                            if cb.clicked() {
                                r.now = if r.now == 2 { 0 } else { 2 };
                            }
                            let (dot, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                            paint_tag_dot(ui, dot.center(), 5.5, r.color);
                            let l = ui.add(egui::Label::new(&r.name).sense(Sense::click()));
                            if l.clicked() {
                                r.now = if r.now == 2 { 0 } else { 2 };
                            }
                        });
                    }
                });
                ui.add_space(8.0);
                ui.label(t!("Nouvelle étiquette (« Cours/1re » pour ranger sous « Cours ») :"));
                dialog::entry(ui, &mut d.new_name, &mut d.focus, t!("Nom de l'étiquette"));
                ui.horizontal(|ui| {
                    color_choice(ui, &mut d.new_color);
                    if ui.button(t!("Ajouter")).clicked() {
                        add = true;
                    }
                });
                if d.has_dir {
                    ui.add_space(8.0);
                    ui.checkbox(&mut d.recursive, t!("Appliquer aussi au contenu des dossiers (sous-dossiers compris)"))
                        .on_hover_text(t!("Les étiquettes cochées sont ajoutées à tout ce que contiennent les dossiers, les étiquettes décochées en sont retirées ; les autres ne changent pas."));
                }
                ui.add_space(4.0);
            },
        );
        // Nouvelle étiquette : ajoutée cochée, au bouton « Ajouter » ou à la validation
        if add || answer == Some(1) {
            if let Some(name) = tags::clean_name(&d.new_name) {
                tags::set_color(&name, d.new_color);
                // Étiquette masquée auparavant : la poser de nouveau la rend visible
                tags::set_hidden(&name, false);
                if let Some(r) = d.rows.iter_mut().find(|r| tags::same(&r.name, &name)) {
                    r.now = 2;
                    r.color = d.new_color;
                } else {
                    d.rows.push(TagRow { name, color: d.new_color, before: 0, now: 2 });
                }
                d.new_name.clear();
                d.new_color = 0;
            }
        }
        match answer {
            Some(1) => {
                // Cochées : ajoutées. Décochées alors qu'au moins un élément les avait :
                // retirées. À moitié cochées ou jamais posées : rien ne change, ce qui
                // protège les étiquettes propres au contenu des dossiers.
                let add: Vec<String> = d.rows.iter().filter(|r| r.now == 2).map(|r| r.name.clone()).collect();
                let remove: Vec<String> = d.rows.iter().filter(|r| r.now == 0 && r.before != 0).map(|r| r.name.clone()).collect();
                for r in d.rows.iter().filter(|r| r.now == 2 && r.before != 2) {
                    if tags::is_hidden(&r.name) {
                        tags::set_hidden(&r.name, false);
                    }
                }
                let recursive = d.recursive && d.has_dir;
                if (add.is_empty() && remove.is_empty()) || (!recursive && d.rows.iter().all(|r| r.now == r.before)) {
                    self.after_tags_change();
                } else if self.tag_job.is_some() {
                    self.error(t!("Une opération sur les étiquettes est déjà en cours"));
                    self.tag_dialog = Some(d);
                } else {
                    self.start_tag_edit(d.paths, add, remove, recursive);
                }
            }
            Some(_) => {}
            None => self.tag_dialog = Some(d),
        }
    }

    /// Ferme « Gérer les étiquettes » et arrête une recherche en cours
    fn close_tag_manager(&mut self) {
        if let Some(MgrStep::Confirm(c)) = &self.tag_mgr {
            if let Some(s) = &c.scan {
                s.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        self.tag_mgr = None;
    }

    /// Lance le renommage, la fusion ou la suppression sur les éléments choisis
    fn start_tag_job(&mut self, op: tags::TagOp, paths: Vec<PathBuf>) {
        let label = match &op {
            tags::TagOp::Delete(n) => tf!("Retrait de l'étiquette « {} »", n),
            tags::TagOp::Rename(a, b) => tf!("Étiquette « {} » renommée en « {} »", a, b),
        };
        let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (d, c, o, ctx) = (done.clone(), cancel.clone(), op.clone(), self.ctx.clone());
        let total = Arc::new(std::sync::atomic::AtomicUsize::new(paths.len()));
        std::thread::spawn(move || {
            let _ = tx.send(tags::apply(&o, &paths, &c, &d));
            ctx.request_repaint();
        });
        self.tag_job = Some(TagJob { label, op: Some(op), import: false, total, done, cancel, rx, before: tags::snapshot() });
    }

    /// Lance l'analyse : chaque fichier est comparé au fichier de règles (dossiers,
    /// nom, texte du document). Tout se passe dans un fil ; la fenêtre reste libre.
    fn start_suggest(&mut self, paths: Vec<PathBuf>) {
        if self.suggest_job.is_some() {
            self.error(t!("Une recherche de suggestions est déjà en cours"));
            return;
        }
        let rules = tags::rules();
        if rules.is_empty() {
            self.error(t!("Aucune règle : créez le fichier de règles des étiquettes (voir le Guide)"));
            return;
        }
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let total = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (t, d, c, ctx) = (total.clone(), done.clone(), cancel.clone(), self.ctx.clone());
        let hidden = tags::hidden_list();
        std::thread::spawn(move || {
            // 5000 fichiers au plus par analyse : au-delà, mieux vaut procéder par dossier
            let files = tags::files_under(&paths, 5000, &c);
            t.store(files.len(), Ordering::Relaxed);
            let mut out = Vec::new();
            for f in &files {
                if c.load(Ordering::Relaxed) {
                    break;
                }
                let existing = tags::read(f);
                let text = preview::plain_text(f);
                let s = tags::suggest(f, text.as_deref(), &rules, &existing, &hidden);
                if !s.is_empty() {
                    out.push((f.clone(), s));
                }
                d.fetch_add(1, Ordering::Relaxed);
            }
            let _ = tx.send((d.load(Ordering::Relaxed), out));
            ctx.request_repaint();
        });
        self.suggest_job = Some(SuggestJob { total, done, cancel, rx });
    }

    /// Export : un fichier texte dans le dossier affiché (ou le dossier personnel),
    /// « arbora-etiquettes-AAAA-MM-JJ.txt ». Il contient des données personnelles :
    /// à garder pour soi.
    fn export_tags(&mut self) {
        let home = dirs::home_dir();
        let dir = if self.current.is_dir() && !self.is_virtual() { self.current.clone() } else { home.clone().unwrap_or_default() };
        let (text, n) = tags::export_text(home.as_deref());
        let name = format!("{}-{}.txt", tags::EXPORT_PREFIX, chrono::Local::now().format("%Y-%m-%d"));
        let target = fs_ops::unique_path(&dir, &name);
        match fs::write(&target, text) {
            Ok(()) => {
                self.info(tf!("{} éléments exportés dans « {} »", n, name_of(&target)));
                if dir == self.current {
                    self.reload();
                    self.select_if_present(target);
                }
            }
            Err(e) => self.error(tf!("Impossible d'exporter les étiquettes : {}", e)),
        }
    }

    /// Pose et retire des étiquettes sur une sélection, et sur tout le contenu des
    /// dossiers si `recursive` : en arrière-plan, avec progression, Annuler et Ctrl+Z
    fn start_tag_edit(&mut self, paths: Vec<PathBuf>, add: Vec<String>, remove: Vec<String>, recursive: bool) {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        let before = tags::snapshot();
        let total = Arc::new(AtomicUsize::new(if recursive { 0 } else { paths.len() }));
        let done = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (t, d, c, ctx) = (total.clone(), done.clone(), cancel.clone(), self.ctx.clone());
        let label = if recursive {
            tf!("Étiquettes de {} dossiers et de leur contenu", paths.iter().filter(|p| p.is_dir()).count())
        } else {
            tf!("Étiquettes de {} éléments", paths.len())
        };
        std::thread::spawn(move || {
            // 50 000 éléments au plus : au-delà, mieux vaut procéder dossier par dossier
            let items = tags::items_under(&paths, recursive, 50_000, &c);
            t.store(items.len(), Ordering::Relaxed);
            let _ = tx.send(tags::edit_many(&items, &add, &remove, &c, &d));
            ctx.request_repaint();
        });
        self.tag_job = Some(TagJob { label, op: None, import: false, total, done, cancel, rx, before });
    }

    /// Import en arrière-plan, comme un renommage : progression, Annuler, Ctrl+Z
    fn import_tags(&mut self, p: &Path) {
        if self.tag_job.is_some() {
            self.error(t!("Une opération sur les étiquettes est déjà en cours"));
            return;
        }
        let home = dirs::home_dir();
        let Some(e) = fs::read_to_string(p).ok().and_then(|t| tags::parse_export(&t, home.as_deref())) else {
            self.error(t!("Ce fichier n'est pas un export d'étiquettes d'Arbora"));
            return;
        };
        let before = tags::snapshot();
        let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let (d, c, ctx) = (done.clone(), cancel.clone(), self.ctx.clone());
        let total = Arc::new(std::sync::atomic::AtomicUsize::new(e.items.len()));
        std::thread::spawn(move || {
            let _ = tx.send(tags::import(&e, &c, &d));
            ctx.request_repaint();
        });
        let label = tf!("Import des étiquettes de « {} »", short_middle(&name_of(p), 32));
        self.tag_job = Some(TagJob { label, op: None, import: true, total, done, cancel, rx, before });
    }

    /// Portée de la recherche, gardée dans les Préférences
    fn search_scope(&self) -> search::Scope {
        search::Scope::from_key(&self.settings.search_scope)
    }

    fn set_search_scope(&mut self, s: search::Scope) {
        if s != self.search_scope() {
            self.settings.search_scope = s.key().to_string();
            self.save_settings();
            // Relance tout de suite avec la nouvelle portée
            self.search_due = Some(Instant::now());
        }
    }

    /// À chaque image : lance la recherche après une courte pause de frappe, reçoit
    /// les résultats, et quitte la vue des résultats quand la recherche est vidée
    fn search_tick(&mut self, ctx: &egui::Context) {
        let in_results = search::is_search_path(&self.current);
        let text = self.search.trim().to_string();
        let scope = self.search_scope();
        // Plus de recherche, ou portée « Ce dossier » : retour au dossier de départ
        if text.is_empty() || !self.searching || scope == search::Scope::Folder {
            if let Some(r) = self.search_run.take() {
                r.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            self.search_due = None;
            self.search_sent = (String::new(), scope);
            self.search_typed = text;
            if in_results {
                self.exit_search();
            }
            return;
        }
        // On a quitté la vue des résultats (barre latérale, Retour…) : on arrête
        if !in_results && self.search_run.is_some() {
            if let Some(r) = self.search_run.take() {
                r.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            self.search_sent = (String::new(), scope);
        }
        // Une frappe : relance 200 ms plus tard (pas à chaque lettre)
        if text != self.search_typed {
            self.search_typed = text.clone();
            self.search_due = Some(Instant::now() + Duration::from_millis(200));
        } else if self.search_due.is_none() && (text != self.search_sent.0 || scope != self.search_sent.1) {
            self.search_due = Some(Instant::now());
        }
        if let Some(due) = self.search_due {
            let now = Instant::now();
            if now >= due {
                self.search_due = None;
                self.start_search(text, scope);
            } else {
                ctx.request_repaint_after(due - now);
            }
        }
        self.poll_search(ctx);
    }

    /// Lance la recherche et affiche la vue des résultats
    fn start_search(&mut self, text: String, scope: search::Scope) {
        if let Some(r) = self.search_run.take() {
            r.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let in_results = search::is_search_path(&self.current);
        let origin = if in_results { self.search_origin.clone() } else { self.current.clone() };
        let home = dirs::home_dir().unwrap_or_default();
        // « Sous-dossiers » depuis une vue spéciale (étiquette, Récents…) : partout
        let roots: Vec<PathBuf> = if scope == search::Scope::Sub && origin.is_dir() {
            vec![origin.clone()]
        } else if self.settings.search_roots.is_empty() {
            vec![home]
        } else {
            self.settings.search_roots.clone()
        };
        if !in_results {
            self.search_origin = origin.clone();
            let old = std::mem::replace(&mut self.current, search::search_path());
            self.back.push(old);
            self.forward.clear();
            self.watch.set(None);
        }
        self.entries.clear();
        self.selected = None;
        self.multi.clear();
        self.load_error = None;
        self.search_sent = (text.clone(), scope);

        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();
        let (c, s, ctx) = (cancel.clone(), seen.clone(), self.ctx.clone());
        let exclude = search::parse_exclude(&self.settings.search_exclude);
        let query = search::Query::parse(&text);
        let hidden = self.show_hidden;
        std::thread::spawn(move || {
            let wake = move || ctx.request_repaint();
            search::run(&roots, &exclude, &query, hidden, &c, &s, &tx, &wake);
        });
        self.search_run = Some(SearchRun { rx, cancel, seen, have: HashSet::new(), finished: false });
    }

    /// Résultats reçus depuis l'image précédente, triés avec le reste
    fn poll_search(&mut self, ctx: &egui::Context) {
        let Some(r) = &mut self.search_run else { return };
        if r.finished {
            return;
        }
        let mut added = false;
        loop {
            match r.rx.try_recv() {
                Ok(batch) => {
                    for e in batch {
                        if r.have.insert(e.path.clone()) {
                            self.entries.push(e);
                            added = true;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    r.finished = true;
                    break;
                }
            }
        }
        if !r.finished {
            // Compteur « éléments parcourus » à jour, même sans nouveau résultat
            ctx.request_repaint_after(Duration::from_millis(150));
        }
        if added {
            self.sort_entries();
        }
    }

    /// Retour au dossier d'où la recherche est partie ; le texte reste, pour filtrer
    /// ce dossier si la portée « Ce dossier » est choisie
    fn exit_search(&mut self) {
        let to = if self.back.last() == Some(&self.search_origin) {
            self.back.pop()
        } else {
            None
        }
        .or_else(|| self.search_origin.is_dir().then(|| self.search_origin.clone()))
        .or_else(dirs::home_dir)
        .unwrap_or_default();
        self.current = to;
        self.selected = None;
        self.multi.clear();
        self.reload();
    }

    fn poll_suggest(&mut self) {
        let Some(j) = &self.suggest_job else { return };
        let Ok((analysed, items)) = j.rx.try_recv() else { return };
        self.suggest_job = None;
        if items.is_empty() {
            self.info(tf!("Aucune suggestion pour {} fichiers", analysed));
        } else {
            self.suggest_review = Some(SuggestReview { analysed, items });
        }
    }

    /// Vérification des suggestions : une ligne par fichier, une case par étiquette
    /// proposée (cochée d'avance si la règle est sûre). Rien n'est écrit sans « Appliquer ».
    fn suggest_review_ui(&mut self, ctx: &egui::Context) {
        let Some(mut r) = self.suggest_review.take() else { return };
        let checked: usize = r.items.iter().map(|(_, s)| s.iter().filter(|x| x.checked).count()).sum();
        let body = tf!("{} fichiers analysés, {} avec des suggestions, {} étiquettes cochées.", r.analysed, r.items.len(), checked);
        let mut all: Option<bool> = None;
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "suggestions",
                heading: t!("Étiquettes suggérées"),
                body: &body,
                buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Appliquer"), dialog::Look::Suggested)],
                cancel: 0,
                default: None,
            },
            |ui| {
                ui.horizontal(|ui| {
                    if ui.button(t!("Tout cocher")).clicked() {
                        all = Some(true);
                    }
                    if ui.button(t!("Tout décocher")).clicked() {
                        all = Some(false);
                    }
                });
                ui.add_space(4.0);
                const MAX: usize = 400;
                egui::ScrollArea::vertical().max_height(380.0).auto_shrink([false, true]).show(ui, |ui| {
                    for (p, sugg) in r.items.iter_mut().take(MAX) {
                        let parent = p.parent().map(|x| x.display().to_string()).unwrap_or_default();
                        ui.label(RichText::new(short_middle(&name_of(p), 44)).strong()).on_hover_text(parent);
                        ui.horizontal_wrapped(|ui| {
                            for s in sugg.iter_mut() {
                                let why = match &s.why {
                                    tags::Why::Folder(f) => tf!("Dans le dossier « {} »", f),
                                    tags::Why::Name(w) => tf!("« {} » dans le nom", w),
                                    tags::Why::Text(w) => tf!("« {} » dans le texte", w),
                                };
                                let (dot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                                paint_tag_dot(ui, dot.center(), 4.5, tags::dot_color(&s.tag).unwrap_or(0));
                                ui.checkbox(&mut s.checked, &s.tag).on_hover_text(why);
                            }
                        });
                        ui.add_space(4.0);
                    }
                    if r.items.len() > MAX {
                        ui.label(RichText::new(tf!("… et {} autres fichiers, avec les suggestions cochées d'avance", r.items.len() - MAX)).weak());
                    }
                });
            },
        );
        if let Some(on) = all {
            for (_, s) in &mut r.items {
                for x in s.iter_mut() {
                    x.checked = on;
                }
            }
        }
        match answer {
            None => self.suggest_review = Some(r),
            Some(0) => {}
            Some(_) => {
                // Écriture directe (rapide) ; Ctrl+Z remet les étiquettes d'avant
                let before = tags::snapshot();
                let mut items = Vec::new();
                let mut errors = 0;
                for (p, sugg) in &r.items {
                    let add: Vec<&tags::Suggestion> = sugg.iter().filter(|s| s.checked).collect();
                    if add.is_empty() {
                        continue;
                    }
                    let cur = tags::read(p);
                    let mut next = cur.clone();
                    for s in add {
                        if !next.iter().any(|t| tags::same(t, &s.tag)) {
                            next.push(s.tag.clone());
                        }
                    }
                    if next != cur {
                        match tags::write(p, &next) {
                            Ok(()) => items.push((p.clone(), cur)),
                            Err(e) => {
                                errors += 1;
                                if errors <= 5 {
                                    self.error(tf!("Impossible d'étiqueter « {} » : {}", name_of(p), e));
                                }
                            }
                        }
                    }
                }
                let n = items.len();
                if n > 0 {
                    self.push_undo(ops::Undo::Tags(tags::TagUndo { items, before }));
                    self.info(tf!("Étiquettes changées sur {} éléments (Ctrl+Z pour annuler)", n));
                }
                self.after_tags_change();
            }
        }
    }

    /// Fin de l'opération en arrière-plan : liste des étiquettes, Ctrl+Z, messages
    fn poll_tag_job(&mut self) {
        let Some(j) = &self.tag_job else { return };
        let Ok(r) = j.rx.try_recv() else { return };
        let j = self.tag_job.take().unwrap();
        if let (Some(op), false) = (&j.op, r.cancelled) {
            tags::finish(op);
        }
        let n = r.items.len();
        if n > 0 || !r.cancelled {
            self.push_undo(ops::Undo::Tags(tags::TagUndo { items: r.items, before: j.before }));
        }
        for e in r.errors.iter().take(5) {
            self.error(e.clone());
        }
        if r.errors.len() > 5 {
            self.error(tf!("… et {} autres erreurs", r.errors.len() - 5));
        }
        if r.cancelled {
            self.info(tf!("Opération arrêtée après {} éléments (Ctrl+Z pour revenir en arrière)", n));
        } else if j.import {
            self.info(tf!("Étiquettes importées sur {} éléments, {} introuvables sur cet ordinateur (Ctrl+Z pour annuler)", n, r.missing));
        } else if r.errors.is_empty() {
            self.info(tf!("Étiquettes changées sur {} éléments (Ctrl+Z pour annuler)", n));
        }
        // Vue de l'étiquette renommée ou supprimée : on suit, ou on en sort
        if let Some(cur) = tags::tag_of_path(&self.current) {
            if let (Some(op), false) = (&j.op, r.cancelled) {
                if tags::same(&cur, op.name()) {
                    match op {
                        tags::TagOp::Rename(_, to) => self.navigate(tags::tag_path(to)),
                        tags::TagOp::Delete(_) => {
                            if let Some(h) = dirs::home_dir() {
                                self.navigate(h);
                            }
                        }
                    }
                }
            }
        }
        self.after_tags_change();
    }

    /// « Gérer les étiquettes » : liste, saisie d'un nouveau nom, puis vérification
    /// des éléments trouvés avant d'appliquer
    fn tag_manager_ui(&mut self, ctx: &egui::Context) {
        self.poll_tag_job();
        self.poll_suggest();
        self.suggest_review_ui(ctx);
        let Some(step) = self.tag_mgr.take() else { return };
        let next = match step {
            MgrStep::List(sel) => self.tag_list_ui(ctx, sel),
            MgrStep::Rename { from, to, focus } => self.tag_rename_ui(ctx, from, to, focus),
            MgrStep::Confirm(c) => self.tag_confirm_ui(ctx, c),
        };
        // Une action pendant l'affichage a pu ouvrir une autre étape
        if self.tag_mgr.is_none() {
            self.tag_mgr = next;
        }
    }

    /// Liste des étiquettes. Un clic sur une ligne la choisit ; ses actions
    /// s'affichent en dessous, en boutons avec du texte (pas de menu par-dessus la
    /// boîte de dialogue : il passait sous la carte et ne répondait pas)
    fn tag_list_ui(&mut self, ctx: &egui::Context, mut selected: Option<String>) -> Option<MgrStep> {
        let defs = tags::defs();
        let counts = tags::counts();
        let mut next: Option<MgrStep> = None;
        let mut color: Option<(String, u8)> = None;
        let mut hide: Option<(String, bool)> = None;
        let mut export = false;
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "gerer_etiquettes",
                heading: t!("Gérer les étiquettes"),
                body: if defs.is_empty() { t!("Aucune étiquette pour l'instant.") } else { t!("Cliquez sur une étiquette pour la modifier.") },
                buttons: &[(t!("Fermer"), dialog::Look::Normal)],
                cancel: 0,
                default: Some(0),
            },
            |ui| {
                egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
                    for d in &defs {
                        let hidden = tags::is_hidden(&d.name);
                        let n = counts.get(&d.name.to_lowercase()).copied().unwrap_or(0);
                        let is_sel = selected.as_deref().map_or(false, |s| tags::same(s, &d.name));
                        // Ligne entière cliquable : pastille, nom, nombre d'éléments
                        let h = 30.0;
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
                        let v = ui.visuals();
                        if is_sel {
                            ui.painter().rect_filled(rect, 6.0, v.selection.bg_fill.gamma_multiply(0.35));
                        } else if resp.hovered() {
                            ui.painter().rect_filled(rect, 6.0, v.widgets.hovered.weak_bg_fill);
                        }
                        paint_tag_dot(ui, pos2(rect.left() + 12.0, rect.center().y), 5.5, d.color);
                        let body = body_size(ui);
                        let name_color = if hidden { v.weak_text_color() } else { v.text_color() };
                        let label = if hidden { tf!("{} (masquée)", d.name) } else { d.name.clone() };
                        ui.painter().with_clip_rect(rect).text(
                            pos2(rect.left() + 28.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(body),
                            name_color,
                        );
                        ui.painter().text(
                            pos2(rect.right() - 8.0, rect.center().y),
                            Align2::RIGHT_CENTER,
                            tf!("{} élém.", n),
                            FontId::proportional(body * 0.85),
                            v.weak_text_color(),
                        );
                        let resp = resp.on_hover_text(t!("Cliquez pour modifier cette étiquette"));
                        if resp.clicked() {
                            selected = if is_sel { None } else { Some(d.name.clone()) };
                        }
                        if !is_sel {
                            continue;
                        }
                        // Actions de l'étiquette choisie
                        ui.indent(("actions_etiquette", &d.name), |ui| {
                            ui.add_space(2.0);
                            ui.label(RichText::new(t!("Couleur")).weak().small());
                            ui.horizontal(|ui| {
                                let mut c = d.color;
                                color_choice(ui, &mut c);
                                if c != d.color {
                                    color = Some((d.name.clone(), c));
                                }
                            });
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                if ui.button(t!("Renommer ou fusionner…")).clicked() {
                                    next = Some(MgrStep::Rename { from: d.name.clone(), to: d.name.clone(), focus: true });
                                }
                                let hide_label = if hidden { t!("Afficher de nouveau") } else { t!("Masquer") };
                                if ui.button(hide_label).clicked() {
                                    hide = Some((d.name.clone(), !hidden));
                                }
                                if ui.button(RichText::new(t!("Supprimer…")).color(ui.visuals().error_fg_color)).clicked() {
                                    next = Some(MgrStep::Confirm(Box::new(tag_confirm(tags::TagOp::Delete(d.name.clone()), true))));
                                }
                            });
                            ui.add_space(6.0);
                        });
                    }
                });
                ui.add_space(4.0);
                ui.label(RichText::new(t!("Une étiquette masquée reste sur les fichiers, mais n'apparaît plus dans Arbora.")).weak().small());
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);
                if ui.button(t!("Exporter les étiquettes")).clicked() {
                    export = true;
                }
                ui.label(
                    RichText::new(t!("Le fichier va dans le dossier affiché. Pour importer : clic droit sur ce fichier, puis « Importer ces étiquettes ». Il contient des données personnelles."))
                        .weak()
                        .small(),
                );
            },
        );
        if export {
            self.export_tags();
        }
        if let Some((n, c)) = color {
            tags::set_color(&n, c);
        }
        if let Some((n, h)) = hide {
            tags::set_hidden(&n, h);
            self.after_tags_change();
        }
        if answer.is_some() {
            return None;
        }
        Some(next.unwrap_or(MgrStep::List(selected)))
    }

    fn tag_rename_ui(&mut self, ctx: &egui::Context, from: String, mut to: String, mut focus: bool) -> Option<MgrStep> {
        let heading = tf!("Renommer « {} »", short_middle(&from, 32));
        let body = tf!("Si le nouveau nom existe déjà, les deux étiquettes sont fusionnées. Les sous-étiquettes « {}/… » suivent.", from);
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "renommer_etiquette",
                heading: &heading,
                body: &body,
                buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Continuer"), dialog::Look::Suggested)],
                cancel: 0,
                default: Some(1),
            },
            |ui| {
                dialog::entry(ui, &mut to, &mut focus, t!("Nouveau nom"));
                if tags::defs().iter().any(|d| tags::same(&d.name, to.trim()) && !tags::same(&d.name, &from)) {
                    ui.label(RichText::new(t!("Cette étiquette existe : les deux seront fusionnées.")).weak().small());
                }
            },
        );
        match answer {
            Some(0) => Some(MgrStep::List(None)),
            Some(_) => match tags::clean_name(&to) {
                None => {
                    self.error(t!("Nom invalide"));
                    Some(MgrStep::Rename { from, to, focus: true })
                }
                // Même nom : seule la casse peut changer
                Some(n) if n == from => Some(MgrStep::List(None)),
                Some(n) => Some(MgrStep::Confirm(Box::new(tag_confirm(tags::TagOp::Rename(from, n), true)))),
            },
            None => Some(MgrStep::Rename { from, to, focus }),
        }
    }

    fn tag_confirm_ui(&mut self, ctx: &egui::Context, mut c: Box<TagConfirm>) -> Option<MgrStep> {
        use std::sync::atomic::Ordering;
        // Fin de la recherche complète : les nouveaux éléments s'ajoutent, cochés
        if let Some(s) = &c.scan {
            match s.rx.try_recv() {
                Ok(v) => {
                    for p in v {
                        if !c.found.iter().any(|(x, _)| *x == p) {
                            c.found.push((p, true));
                        }
                    }
                    c.scan = None;
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(150)),
                Err(mpsc::TryRecvError::Disconnected) => c.scan = None,
            }
        }
        let merge = matches!(&c.op, tags::TagOp::Rename(_, to) if tags::defs().iter().any(|d| tags::same(&d.name, to)));
        let (heading, action, look) = match &c.op {
            tags::TagOp::Delete(n) => (tf!("Supprimer l'étiquette « {} » ?", short_middle(n, 32)), t!("Supprimer"), dialog::Look::Destructive),
            tags::TagOp::Rename(a, b) if merge => (tf!("Fusionner « {} » dans « {} » ?", a, b), t!("Fusionner"), dialog::Look::Suggested),
            tags::TagOp::Rename(a, b) => (tf!("Renommer « {} » en « {} » ?", a, b), t!("Renommer"), dialog::Look::Suggested),
        };
        let checked = c.found.iter().filter(|(_, on)| *on).count();
        let body = tf!("{} éléments trouvés, {} cochés. Les fichiers eux-mêmes ne changent pas.", c.found.len(), checked);
        let current = self.current.clone();
        let mut start_scan = false;
        let mut stop_scan = false;
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "confirmer_etiquette",
                heading: &heading,
                body: &body,
                buttons: &[(t!("Annuler"), dialog::Look::Normal), (action, look)],
                cancel: 0,
                default: None,
            },
            |ui| {
                ui.label(RichText::new(t!("Arbora connaît les éléments déjà ouverts. Pour trouver aussi les autres, cherchez dans :")).weak().small());
                let mut remove = None;
                for (i, r) in c.roots.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.small_button(t!("Retirer")).on_hover_text(t!("Retirer de la liste")).clicked() {
                            remove = Some(i);
                        }
                        ui.label(short_middle(&r.display().to_string(), 44)).on_hover_text(r.display().to_string());
                    });
                }
                if let Some(i) = remove {
                    c.roots.remove(i);
                    tags::set_scan_roots(&c.roots);
                }
                ui.horizontal(|ui| {
                    let can_add = current.is_dir() && !c.roots.contains(&current);
                    if ui.add_enabled(can_add, egui::Button::new(t!("Ajouter le dossier affiché"))).clicked() {
                        c.roots.push(current.clone());
                        tags::set_scan_roots(&c.roots);
                    }
                    if c.scan.is_some() {
                        if ui.button(t!("Arrêter")).clicked() {
                            stop_scan = true;
                        }
                    } else if ui.add_enabled(!c.roots.is_empty(), egui::Button::new(t!("Chercher"))).clicked() {
                        start_scan = true;
                    }
                });
                if let Some(s) = &c.scan {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(tf!("{} éléments parcourus", s.seen.load(Ordering::Relaxed))).weak().small());
                    });
                }
                ui.add_space(6.0);
                const MAX: usize = 300;
                egui::ScrollArea::vertical().max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                    for (p, on) in c.found.iter_mut().take(MAX) {
                        let parent = p.parent().map(|x| x.display().to_string()).unwrap_or_default();
                        ui.checkbox(on, short_middle(&name_of(p), 40)).on_hover_text(parent);
                    }
                    if c.found.len() > MAX {
                        ui.label(RichText::new(tf!("… et {} autres", c.found.len() - MAX)).weak());
                    }
                });
            },
        );
        if stop_scan {
            if let Some(s) = &c.scan {
                s.cancel.store(true, Ordering::Relaxed);
            }
        }
        if start_scan {
            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (tx, rx) = mpsc::channel();
            let (roots, op, cl, sn, ctx2) = (c.roots.clone(), c.op.clone(), cancel.clone(), seen.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(tags::scan(&roots, &op, &cl, &sn));
                ctx2.request_repaint();
            });
            c.scan = Some(TagScan { rx, cancel, seen });
        }
        match answer {
            Some(0) => {
                if let Some(s) = &c.scan {
                    s.cancel.store(true, Ordering::Relaxed);
                }
                c.from_list.then_some(MgrStep::List(None))
            }
            Some(_) => {
                if c.scan.is_some() {
                    self.info(t!("Recherche en cours : attendez la fin ou arrêtez-la"));
                    return Some(MgrStep::Confirm(c));
                }
                if self.tag_job.is_some() {
                    self.error(t!("Une opération sur les étiquettes est déjà en cours"));
                    return Some(MgrStep::Confirm(c));
                }
                let paths: Vec<PathBuf> = c.found.into_iter().filter(|(_, on)| *on).map(|(p, _)| p).collect();
                if paths.is_empty() {
                    // Plus aucun élément : seule la liste des étiquettes change
                    let before = tags::snapshot();
                    tags::finish(&c.op);
                    self.push_undo(ops::Undo::Tags(tags::TagUndo { items: Vec::new(), before }));
                    self.after_tags_change();
                } else {
                    self.start_tag_job(c.op, paths);
                }
                None
            }
            None => Some(MgrStep::Confirm(c)),
        }
    }

    fn compress_ui(&mut self, ctx: &egui::Context) {
        self.poll_tasks();
        self.sp_poll();
        self.cm_poll();
        self.poll_open_done();
        // Double clic sur une archive : extraire ou ouvrir ?
        if let Some(p) = self.archive_ask.clone() {
            let heading = tf!("Extraire « {} » ?", short_middle(&name_of(&p), 36));
            let answer = dialog::alert(
                ctx,
                &self.palette,
                &dialog::Alert {
                    id: "archive",
                    heading: &heading,
                    body: t!("Le contenu sera placé dans ce dossier. « Ouvrir » lance l'application des archives. Le choix par défaut se règle dans les Préférences."),
                    buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Ouvrir"), dialog::Look::Normal), (t!("Extraire"), dialog::Look::Suggested)],
                    cancel: 0,
                    default: Some(2),
                },
                |_| {},
            );
            if answer.is_some() {
                self.archive_ask = None;
            }
            match answer {
                Some(1) => self.open_file(&p),
                Some(2) => self.apply(ctx, Action::Extract(p, archive::Into_::Smart, None)),
                _ => {}
            }
        }

        let Some(mut d) = self.compress.take() else { return };
        let fmts = formats();
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "compresser",
                heading: t!("Créer une archive"),
                body: "",
                buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Créer"), dialog::Look::Suggested)],
                cancel: 0,
                default: Some(1),
            },
            |ui| {
                dialog::entry(ui, &mut d.name, &mut d.focus, t!("Nom de l'archive"));
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    for f in fmts {
                        ui.selectable_value(&mut d.format, *f, f.ext());
                    }
                });
                ui.label(RichText::new(d.format.describe()).weak().small());
            },
        );
        let (go, cancel) = (answer == Some(1), answer == Some(0));
        if go && !d.name.trim().is_empty() {
            self.start_compress(d.paths, &d.name, d.format);
        } else if !go && !cancel {
            self.compress = Some(d);
        }
    }

    fn poll_background(&mut self) {
        // Colonnes de gauche relues en arrière-plan (vue en colonnes)
        while let Ok((dir, mut v)) = self.col_rx.try_recv() {
            sort_list(&mut v, &self.sort, self.gs.dirs_first);
            self.col_cache.insert(dir, v);
        }
        let mut loaded = None;
        if let Some(rx) = &self.loading {
            if let Ok(msg) = rx.try_recv() {
                loaded = Some(msg);
            }
        }
        if let Some((gen, mtime, r)) = loaded {
            self.loading = None;
            // Une demande plus récente a pu remplacer celle-ci
            if gen == self.load_gen {
                self.loaded_mtime = mtime;
                self.finish_load(r);
            }
        }
        // Dossier modifié par une autre application : relecture discrète. On attend
        // la fin d'un renommage, d'une création ou d'un glisser-déposer.
        let busy = self.rename.is_some() || self.new_dialog.is_some() || self.dragging.is_some() || self.lasso.is_some();
        if !busy && self.loading.is_none() {
            if let Some((p, mtime)) = self.watch.changed() {
                if self.settings.auto_refresh && p == self.current && mtime != self.loaded_mtime {
                    self.soft_reload = true;
                    self.keep_preview = true;
                    self.reload();
                }
            }
        }
        if let Some(rx) = &self.app_rx {
            if let Ok(idx) = rx.try_recv() {
                self.app_index = Some(Arc::new(idx));
                self.app_rx = None;
                if let Some(t) = self.selected.clone() {
                    self.request_open_info(t);
                }
            }
        }
        if let Some(rx) = &self.open_rx {
            while let Ok(info) = rx.try_recv() {
                self.open_info = Some(info);
            }
        }
        while let Ok((gen, p)) = self.preview_rx.try_recv() {
            if gen == self.preview_gen {
                self.preview = Some(p);
            }
        }
        while let Ok((gen, counts)) = self.count_rx.try_recv() {
            if gen != self.dir_gen {
                continue;
            }
            let map: std::collections::HashMap<PathBuf, Option<usize>> = counts.into_iter().collect();
            for e in self.entries.iter_mut() {
                if let Some(n) = map.get(&e.path) {
                    e.child_count = *n;
                }
            }
            if self.sort.contains(SortBy::Size) {
                self.sort_entries();
            }
        }
    }

    /// Éléments concernés par une action sur `p` : toute la sélection si `p` en fait partie
    fn targets(&self, p: &Path) -> Vec<PathBuf> {
        if self.multi.len() > 1 && self.multi.contains(p) {
            self.entries.iter().filter(|e| self.multi.contains(&e.path)).map(|e| e.path.clone()).collect()
        } else {
            vec![p.to_path_buf()]
        }
    }

    fn select(&mut self, p: PathBuf) {
        self.multi.clear();
        self.multi.insert(p.clone());
        if self.selected.as_ref() != Some(&p) {
            self.selected = Some(p);
            self.refresh_preview();
        }
    }

    fn visible(&self) -> Vec<usize> {
        // La recherche ignore majuscules et accents, sans allocation par fichier.
        // Un mot commençant par « # » cherche une étiquette : « #examens 2026 ».
        let raw = self.search.trim();
        let tag_terms: Vec<String> = raw
            .split_whitespace()
            .filter_map(|w| w.strip_prefix('#'))
            .filter(|w| !w.is_empty())
            .map(crate::natural::sort_key)
            .collect();
        let words: Vec<&str> = raw.split_whitespace().filter(|w| !w.starts_with('#')).collect();
        let q = crate::natural::sort_key(&words.join(" "));
        if q.is_empty() && tag_terms.is_empty() {
            return (0..self.entries.len()).collect();
        }
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| q.is_empty() || e.key.contains(&q))
            .filter(|(_, e)| {
                tag_terms.iter().all(|w| e.tags.iter().any(|t| crate::natural::sort_key(t).contains(w.as_str())))
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn selected_entry(&self) -> Option<&Entry> {
        let s = self.selected.as_ref()?;
        self.entries.iter().find(|e| &e.path == s)
    }

    fn in_trash(&self) -> bool {
        fs_ops::trash_files_dir()
            .map(|t| self.current.starts_with(t))
            .unwrap_or(false)
    }

    fn navigate(&mut self, path: PathBuf) {
        if path == self.current {
            return;
        }
        // Disque SharePoint pas encore monté : on le monte, puis on l'ouvre
        if let Some(d) = self.sp_target(&path) {
            self.sp_mount(d, true);
            return;
        }
        // Coffre Cryptomator : mot de passe d'abord, puis le contenu déchiffré
        if self.cm_target(&path) {
            self.cm_open(path);
            return;
        }
        if !path.is_dir() && !matches_virtual(&path) {
            self.error(tf!("« {} » n'est pas un dossier accessible", path.display()));
            return;
        }
        let old = std::mem::replace(&mut self.current, path);
        self.reuse_columns(&old);
        // La vue des résultats n'entre pas dans l'historique : son dossier de départ y est déjà
        if !search::is_search_path(&old) {
            self.back.push(old);
        }
        self.forward.clear();
        self.after_move();
    }

    /// Vue en colonnes : rien n'est relu avant d'être affiché quand on se déplace
    /// dans l'arbre. Le dossier quitté devient une colonne de gauche avec le contenu
    /// déjà en mémoire ; le dossier atteint, s'il était une colonne de gauche,
    /// reprend le sien. Les deux sont relus ensuite en arrière-plan, sans effacer
    /// l'affichage. Avant, la colonne cliquée restait vide le temps de la relecture
    /// (longue sur un dossier synchronisé), et le clic semblait ne rien faire.
    fn reuse_columns(&mut self, old: &Path) {
        if self.view != ViewMode::Columns || matches_virtual(old) || matches_virtual(&self.current) {
            return;
        }
        let prev = std::mem::take(&mut self.entries);
        if let Some(v) = self.col_cache.remove(&self.current) {
            self.entries = v;
            self.soft_reload = true;
        }
        // Gardé seulement si le dossier quitté reste affiché (on est descendu)
        if !prev.is_empty() && self.current.starts_with(old) {
            self.col_cache.insert(old.to_path_buf(), prev);
        }
    }

    /// Change de vue. La vue en colonnes repart de l'arbre du dossier affiché et
    /// fait défiler jusqu'à la dernière colonne.
    fn set_view(&mut self, v: ViewMode) {
        if v == self.view {
            return;
        }
        self.view = v;
        self.scroll_to_selected = true;
        self.col_count = 0;
        if v == ViewMode::Columns {
            self.col_fresh.clear();
            self.sync_col_root();
        }
    }

    /// Vue en colonnes : la première colonne ne bouge pas tant qu'on reste dans son
    /// arbre (on descend, on remonte, on change de branche). Ailleurs, elle repart du
    /// dossier personnel, ou du dossier affiché s'il est hors du dossier personnel.
    fn sync_col_root(&mut self) {
        let special = self.is_virtual() || self.in_trash();
        let keep = !special
            && !self.col_root.as_os_str().is_empty()
            && self.current.starts_with(&self.col_root)
            && (self.show_hidden || !hidden_between(&self.col_root, &self.current));
        if !keep {
            self.col_root = column_root(&self.current, self.show_hidden, special);
        }
    }

    fn after_move(&mut self) {
        self.selected = None;
        self.pending_select = None;
        self.multi.clear();
        self.search.clear();
        self.searching = false;
        self.thumbs.clear();
        self.path_edit = None;
        self.quicklook = false;
        self.reload();
    }

    fn go_back(&mut self) {
        if let Some(p) = self.back.pop() {
            let old = std::mem::replace(&mut self.current, p);
            self.reuse_columns(&old);
            if !search::is_search_path(&old) {
                self.forward.push(old.clone());
            }
            self.after_move();
            self.select_if_present(old);
        }
    }

    fn go_forward(&mut self) {
        if let Some(p) = self.forward.pop() {
            let old = std::mem::replace(&mut self.current, p);
            self.reuse_columns(&old);
            self.back.push(old);
            self.after_move();
        }
    }

    fn go_up(&mut self) {
        if self.is_virtual() {
            return;
        }
        if let Some(parent) = self.current.parent().map(|p| p.to_path_buf()) {
            let child = self.current.clone();
            self.navigate(parent);
            // Comme GNOME : le dossier d'où l'on vient reste sélectionné
            self.select_if_present(child);
        }
    }

    fn select_if_present(&mut self, p: PathBuf) {
        // Dossier encore en lecture (réseau, dossier lent) : sélection faite à l'arrivée
        if self.loading.is_some() {
            self.pending_select = Some(PendingSelect::Path(p));
            return;
        }
        if self.entries.iter().any(|e| e.path == p) {
            self.select(p);
            self.scroll_to_selected = true;
        }
    }

    fn open(&mut self, p: PathBuf) {
        if let Some(d) = self.sp_target(&p) {
            self.sp_mount(d, true);
            return;
        }
        // Ordinateur du réseau : on s'y connecte
        if p.to_string_lossy().contains("://") {
            let uri = p.to_string_lossy().into_owned();
            // Serveur enregistré : identifiants connus, mot de passe pris dans le trousseau
            match self.servers.iter().find(|s| s.uri() == uri).filter(|s| !s.user.is_empty()).cloned() {
                Some(s) => self.start_mount_saved(s),
                None => self.start_mount(uri, None),
            }
            return;
        }
        if p.is_dir() {
            self.navigate(p);
        } else if archive::kind(&p).is_some() && self.settings.archive_open != "ouvrir" && !self.in_trash() {
            if self.settings.archive_open == "extraire" {
                let a = Action::Extract(p, archive::Into_::Smart, None);
                let ctx = self.ctx.clone();
                self.apply(&ctx, a);
            } else {
                self.archive_ask = Some(p);
            }
        } else {
            self.open_file(&p);
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let vis = self.visible();
        if vis.is_empty() {
            return;
        }
        let cur = self
            .selected
            .as_ref()
            .and_then(|s| vis.iter().position(|&i| &self.entries[i].path == s));
        let next = match cur {
            None => {
                if delta > 0 {
                    0
                } else {
                    vis.len() - 1
                }
            }
            Some(c) => (c as isize + delta).clamp(0, vis.len() as isize - 1) as usize,
        };
        let p = self.entries[vis[next]].path.clone();
        self.select(p);
        self.scroll_to_selected = true;
    }

    fn select_index(&mut self, last: bool) {
        let vis = self.visible();
        let idx = if last { vis.last() } else { vis.first() };
        if let Some(&i) = idx {
            let p = self.entries[i].path.clone();
            self.select(p);
            self.scroll_to_selected = true;
        }
    }

    fn info(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), false, Instant::now()));
    }

    fn error(&mut self, msg: impl Into<String>) {
        self.status = Some((msg.into(), true, Instant::now()));
    }

    fn paste(&mut self) {
        let Some(clip) = self.clipboard.clone() else {
            return;
        };
        if self.in_trash() || self.is_virtual() {
            return;
        }
        let kind = if clip.cut { ops::OpKind::Move } else { ops::OpKind::Copy };
        let dir = self.current.clone();
        self.transfer(kind, clip.paths.clone(), dir, true);
        if clip.cut {
            self.clipboard = None;
        }
    }

    /// Au démarrage sur le dernier dossier : rouvre aussi les autres onglets de la
    /// séance précédente, dans leur ordre, et garde actif celui du dernier dossier
    fn restore_tabs(&mut self) {
        let saved = self.settings.tabs.clone();
        if !self.settings.start_last || saved.len() < 2 || self.settings.last_folder.as_ref() != Some(&self.current) {
            return;
        }
        let dirs: Vec<PathBuf> = saved.into_iter().filter(|p| p.is_dir()).collect();
        let Some(active) = dirs.iter().position(|p| *p == self.current) else { return };
        self.tabs = dirs
            .into_iter()
            .enumerate()
            .map(|(i, p)| Tab { id: i as u64, current: p, back: Vec::new(), forward: Vec::new(), selected: None, multi: HashSet::new() })
            .collect();
        self.next_tab_id = self.tabs.len() as u64;
        self.tab = active;
    }

    fn snapshot(&self) -> Tab {
        Tab {
            id: self.tabs.get(self.tab).map_or(0, |t| t.id),
            current: self.current.clone(),
            back: self.back.clone(),
            forward: self.forward.clone(),
            selected: self.selected.clone(),
            multi: self.multi.clone(),
        }
    }

    fn switch_tab(&mut self, to: usize) {
        if to >= self.tabs.len() || to == self.tab {
            return;
        }
        self.tabs[self.tab] = self.snapshot();
        self.tab = to;
        let t = self.tabs[to].clone();
        self.current = t.current;
        self.back = t.back;
        self.forward = t.forward;
        self.search.clear();
        self.searching = false;
        self.path_edit = None;
        self.reload();
        self.multi = t.multi.into_iter().filter(|p| p.exists() || self.is_virtual()).collect();
        self.selected = t.selected.filter(|p| self.multi.contains(p) || self.entries.iter().any(|e| &e.path == p));
        self.refresh_preview();
        self.scroll_to_selected = true;
    }

    fn new_tab(&mut self, dir: PathBuf) {
        self.tabs[self.tab] = self.snapshot();
        self.next_tab_id += 1;
        let id = self.next_tab_id;
        self.tabs.push(Tab { id, current: dir, back: Vec::new(), forward: Vec::new(), selected: None, multi: HashSet::new() });
        let n = self.tabs.len() - 1;
        // switch_tab sauvegarde l'onglet actif, puis charge le nouveau
        self.switch_tab(n);
    }

    fn close_tab(&mut self, i: usize) {
        if self.tabs.len() <= 1 || i >= self.tabs.len() {
            return;
        }
        let closed = if i == self.tab { self.snapshot() } else { self.tabs[i].clone() };
        self.closed_tabs.push(closed);
        if self.closed_tabs.len() > 10 {
            self.closed_tabs.remove(0);
        }
        if i == self.tab {
            let to = if i + 1 < self.tabs.len() { i + 1 } else { i - 1 };
            self.switch_tab(to);
        }
        self.tabs.remove(i);
        if self.tab > i {
            self.tab -= 1;
        }
    }

    /// Déplace l'onglet `from` à la place `to` ; l'onglet actif reste actif
    fn move_tab(&mut self, from: usize, to: usize) {
        let n = self.tabs.len();
        if from >= n || to >= n || from == to {
            return;
        }
        self.tabs[self.tab] = self.snapshot();
        let t = self.tabs.remove(from);
        self.tabs.insert(to, t);
        self.tab = if self.tab == from {
            to
        } else if from < self.tab && to >= self.tab {
            self.tab - 1
        } else if from > self.tab && to <= self.tab {
            self.tab + 1
        } else {
            self.tab
        };
    }

    fn open_pick(&mut self, kind: ops::OpKind, sources: Vec<PathBuf>) {
        let start = dirs::home_dir().unwrap_or_else(|| self.current.clone());
        let dir = if self.is_virtual() || self.in_trash() { start } else { self.current.clone() };
        let mut d = PickDialog { extract: false, kind, sources, dir: dir.clone(), path_text: String::new(), subdirs: Vec::new() };
        pick_go(&mut d, dir);
        self.pick = Some(d);
    }

    fn push_undo(&mut self, u: ops::Undo) {
        self.undo.push(u);
        if self.undo.len() > 30 {
            self.undo.remove(0);
        }
    }

    /// Lance une copie ou un déplacement en arrière-plan
    fn transfer(&mut self, kind: ops::OpKind, sources: Vec<PathBuf>, dir: PathBuf, undo: bool) {
        let mut keep = Vec::new();
        for src in sources {
            if !src.exists() {
                self.error(tf!("« {} » n'existe plus", name_of(&src)));
            } else if kind == ops::OpKind::Move && src.parent() == Some(dir.as_path()) {
                // Déjà à cet endroit
            } else if src.is_dir() && dir.starts_with(&src) {
                self.error(tf!("Impossible de mettre « {} » dans lui-même", name_of(&src)));
            } else {
                keep.push(src);
            }
        }
        if keep.is_empty() {
            return;
        }
        let items = ops::plan_conflicts(&keep, &dir);
        if items.iter().all(|(_, d)| d.is_some()) {
            let items = items.into_iter().filter_map(|(s, d)| Some((s, d?))).collect();
            self.start_items(kind, items, undo);
        } else {
            self.conflicts = Some(Conflicts {
                kind,
                undo,
                dir,
                items,
                replace: Vec::new(),
                all: false,
                name: String::new(),
                name_for: None,
                info: None,
                focus: true,
            });
        }
    }

    fn start_items(&mut self, kind: ops::OpKind, items: Vec<(PathBuf, PathBuf)>, undo: bool) {
        self.start_replacing(kind, items, Vec::new(), undo);
    }

    /// Lance l'opération ; les destinations de `replace` sont d'abord mises à la corbeille
    fn start_replacing(&mut self, kind: ops::OpKind, items: Vec<(PathBuf, PathBuf)>, replace: Vec<PathBuf>, undo: bool) {
        if items.is_empty() {
            return;
        }
        let c = self.ctx.clone();
        let run = ops::start(kind, items, replace, move || c.request_repaint());
        self.jobs.push(Job { run, undo });
    }

    /// Opérations terminées : historique, rechargement et sélection du résultat
    fn poll_jobs(&mut self) {
        let mut finished = Vec::new();
        let mut i = 0;
        while i < self.jobs.len() {
            match self.jobs[i].run.rx.try_recv() {
                Ok(r) => {
                    let j = self.jobs.remove(i);
                    finished.push((j, r));
                }
                Err(_) => i += 1,
            }
        }
        if !self.jobs.is_empty() {
            // Progression à jour
            self.ctx.request_repaint_after(Duration::from_millis(150));
        }
        for (j, r) in finished {
            let kind = j.run.kind;
            for e in &r.errors {
                self.error(e.clone());
            }
            if r.done.is_empty() {
                if r.cancelled {
                    self.info(t!("Opération annulée"));
                }
                continue;
            }
            if kind == ops::OpKind::Move {
                let mut changed = false;
                for (s, d) in &r.done {
                    changed |= favorites::moved(&mut self.favorites, s, d);
                    tags::moved(s, d);
                }
                if changed {
                    let _ = favorites::save(&self.favorites);
                }
            }
            if j.undo {
                self.push_undo(match kind {
                    ops::OpKind::Move => ops::Undo::Moved(r.done.clone()),
                    ops::OpKind::Copy => ops::Undo::Copied(r.done.iter().map(|(_, d)| d.clone()).collect()),
                });
            }
            self.reload();
            let here: Vec<PathBuf> =
                r.done.iter().map(|(_, d)| d.clone()).filter(|d| d.parent() == Some(self.current.as_path())).collect();
            if !here.is_empty() {
                self.multi = here.iter().cloned().collect();
                self.selected = here.first().cloned();
                self.refresh_preview();
                self.scroll_to_selected = true;
            }
            if r.errors.is_empty() {
                let n = r.done.len();
                let moved = kind == ops::OpKind::Move;
                self.info(match (n, moved) {
                    (1, true) => tf!("« {} » déplacé", name_of(&r.done[0].1)),
                    (1, false) => tf!("« {} » copié", name_of(&r.done[0].1)),
                    (n, true) => tf!("{} éléments déplacés", n),
                    (n, false) => tf!("{} éléments copiés", n),
                });
            }
        }
    }

    /// Ctrl+Z
    fn undo_last(&mut self) {
        let Some(u) = self.undo.pop() else {
            self.info(t!("Rien à annuler"));
            return;
        };
        let what = u.describe();
        let mut err = None;
        match u {
            ops::Undo::Rename(a, b) => {
                if a.exists() {
                    err = Some(tf!("« {} » existe déjà", name_of(&a)));
                } else if let Err(e) = fs::rename(&b, &a) {
                    err = Some(e.to_string());
                } else {
                    if favorites::moved(&mut self.favorites, &b, &a) {
                        let _ = favorites::save(&self.favorites);
                    }
                    tags::moved(&b, &a);
                    self.reload();
                    self.select_if_present(a);
                }
            }
            ops::Undo::Moved(v) => {
                // Remise en place, en arrière-plan (peut être long entre deux disques)
                let items: Vec<(PathBuf, PathBuf)> =
                    v.into_iter().filter(|(s, d)| d.exists() && !s.exists()).map(|(s, d)| (d, s)).collect();
                self.start_items(ops::OpKind::Move, items, false);
            }
            ops::Undo::Copied(v) => {
                for p in v.iter().filter(|p| p.exists()) {
                    if let Err(e) = fs_ops::move_to_trash(p) {
                        err = Some(e.to_string());
                    }
                }
                self.reload();
            }
            ops::Undo::Trashed(v) => {
                let mut back = Vec::new();
                for p in &v {
                    match fs_ops::restore_from_trash(p) {
                        Ok(t) => back.push(t),
                        Err(e) => err = Some(e),
                    }
                }
                self.reload();
                if let Some(first) = back.first().cloned() {
                    self.multi = back.into_iter().collect();
                    self.selected = Some(first);
                    self.refresh_preview();
                    self.scroll_to_selected = true;
                }
            }
            ops::Undo::Tags(u) => {
                if let Some(e) = tags::undo(&u).into_iter().next() {
                    err = Some(e);
                }
                self.after_tags_change();
            }
            ops::Undo::Created(p) => {
                if p.exists() {
                    if let Err(e) = fs_ops::move_to_trash(&p) {
                        err = Some(e.to_string());
                    }
                }
                self.selected = None;
                self.multi.clear();
                self.reload();
            }
        }
        match err {
            Some(e) => self.error(tf!("Annulation impossible : {}", e)),
            None => self.info(tf!("Annulé : {}", what)),
        }
    }

    fn apply(&mut self, ctx: &egui::Context, a: Action) {
        // 1 = couper, 0 = autre (Copier et Couper partagent le même code)
        let a_kind = if matches!(a, Action::Cut(_)) { 1 } else { 0 };
        match a {
            Action::Select(p) => self.select(p),
            Action::Deselect => {
                self.selected = None;
                self.multi.clear();
                self.refresh_preview();
            }
            Action::Click(p, ctrl, shift) => {
                if ctrl {
                    if self.multi.remove(&p) {
                        if self.selected.as_ref() == Some(&p) {
                            self.selected = self.multi.iter().next().cloned();
                            self.refresh_preview();
                        }
                    } else {
                        self.multi.insert(p.clone());
                        self.selected = Some(p);
                        self.refresh_preview();
                    }
                } else if shift && self.selected.is_some() {
                    // Plage entre l'élément principal et celui cliqué, dans l'ordre affiché
                    let vis: Vec<PathBuf> = self.visible().iter().map(|&i| self.entries[i].path.clone()).collect();
                    let a = vis.iter().position(|x| Some(x) == self.selected.as_ref());
                    let b = vis.iter().position(|x| *x == p);
                    if let (Some(a), Some(b)) = (a, b) {
                        self.multi = vis[a.min(b)..=a.max(b)].iter().cloned().collect();
                    }
                } else {
                    self.select(p);
                }
            }
            Action::Context(p) => {
                if !self.multi.contains(&p) {
                    self.select(p);
                }
            }
            Action::SelectAll => {
                self.multi = self.visible().iter().map(|&i| self.entries[i].path.clone()).collect();
                if self.selected.is_none() {
                    if let Some(&i) = self.visible().first() {
                        self.selected = Some(self.entries[i].path.clone());
                        self.refresh_preview();
                    }
                }
            }
            Action::OpenSelection(p) => {
                for t in self.targets(&p) {
                    self.open(t);
                }
            }
            Action::OpenWithDialog(p) => self.open_with_dialog(p),
            Action::OpenTerminal(dir) => {
                if let Some(t) = self.terminal.clone() {
                    if let Err(e) = apps::open_terminal(&t, &dir) {
                        self.error(tf!("Impossible d'ouvrir {} : {}", t.name, e));
                    }
                }
            }
            Action::Properties(p) => self.open_props(p),
            Action::Compress(p) => {
                let paths = self.targets(&p);
                let name = if paths.len() == 1 {
                    let n = name_of(&paths[0]);
                    match n.rfind('.') {
                        Some(i) if i > 0 && !paths[0].is_dir() => n[..i].to_string(),
                        _ => n,
                    }
                } else {
                    t!("Archive").to_string()
                };
                self.compress = Some(CompressDialog { paths, name, focus: true, format: archive::Format::Zip });
            }
            Action::CompressAs(p, format) => {
                let paths = self.targets(&p);
                let name = archive::default_name(&paths);
                self.start_compress(paths, &name, format);
            }
            Action::Extract(src, how, dest) => {
                let dir = dest.or_else(|| src.parent().map(Path::to_path_buf)).unwrap_or_else(|| self.current.clone());
                let label = tf!("Extraction de « {} »", short_middle(&name_of(&src), 36));
                self.spawn_task(label, t!("Extraction impossible"), move || archive::extract(&src, &dir, how));
            }
            Action::ExtractTo(src) => {
                self.open_pick(ops::OpKind::Copy, vec![src]);
                if let Some(d) = &mut self.pick {
                    d.extract = true;
                }
            }
            Action::Restore(p) => {
                let mut ok = 0;
                for t in self.targets(&p) {
                    match fs_ops::restore_from_trash(&t) {
                        Ok(_) => ok += 1,
                        Err(e) => self.error(tf!("Impossible de restaurer « {} » : {}", name_of(&t), e)),
                    }
                }
                if ok > 0 {
                    self.selected = None;
                    self.multi.clear();
                    self.reload();
                    self.info(if ok == 1 { t!("Élément restauré").to_string() } else { tf!("{} éléments restaurés", ok) });
                }
            }
            Action::Transfer(kind, sources, dir) => {
                let trash = fs_ops::trash_files_dir();
                if trash.as_ref().map_or(false, |t| dir == *t) {
                    // Déposer sur la corbeille = mettre à la corbeille
                    let fresh = sources.iter().all(|s| trash.as_ref().map_or(true, |t| !s.starts_with(t)));
                    if let (true, Some(first)) = (fresh, sources.first().cloned()) {
                        self.multi = sources.iter().cloned().collect();
                        self.selected = Some(first.clone());
                        self.apply(ctx, Action::Trash(first));
                    }
                } else {
                    self.transfer(kind, sources, dir, true);
                }
            }
            Action::Undo => self.undo_last(),
            Action::CancelOps => {
                for j in &self.jobs {
                    j.run.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Action::MoveTo(p) => {
                let t = self.targets(&p);
                self.open_pick(ops::OpKind::Move, t);
            }
            Action::CopyTo(p) => {
                let t = self.targets(&p);
                self.open_pick(ops::OpKind::Copy, t);
            }
            Action::NewTab(p) => self.new_tab(p),
            Action::NewWindow(p) => {
                if let Err(e) = spawn_window(&p) {
                    self.error(tf!("Impossible d'ouvrir une nouvelle fenêtre : {}", e));
                }
            }
            Action::RemoveBookmark(p) => match edit_bookmarks(&p, None) {
                Ok(()) => {
                    self.side_dirty = true;
                    self.info(tf!("« {} » retiré des signets", tab_title(&p)));
                }
                Err(e) => self.error(tf!("Signets : {}", e)),
            },
            Action::RenameBookmark(p, label) => self.bm_rename = Some((p, label, true)),
            Action::EmptyTrash => self.confirm_empty = true,
            Action::About => self.about = true,
            Action::OpenPreferences => {
                let shared = if self.prefs.gnome.is_some() { Shared::from_gs(&self.gs) } else { Shared::from_settings(&self.settings) };
                self.prefs_win = Some(PrefsWin {
                    shared,
                    settings: self.settings.clone(),
                    terminals: apps::installed_terminals(),
                    test: None,
                });
            }
            Action::TrashSettings => {
                // GNOME 46 et suivants : Confidentialité > Historique et corbeille
                let ok = std::process::Command::new("gnome-control-center").arg("privacy").spawn().is_ok();
                if !ok {
                    self.error(t!("Impossible d'ouvrir les Paramètres"));
                }
            }
            Action::StartDrag(p) => {
                if !self.multi.contains(&p) {
                    self.select(p.clone());
                }
                let t = self.targets(&p);
                if !self.is_virtual() || !t.iter().any(|x| x.to_string_lossy().contains("://")) {
                    self.dragging = Some(t);
                }
            }
            Action::CloseTab(i) => self.close_tab(i),
            Action::CloseOtherTabs(keep) => {
                self.switch_tab(keep);
                // Du dernier au premier, pour ne pas décaler les indices restants
                for i in (0..self.tabs.len()).rev() {
                    if i != self.tab {
                        self.close_tab(i);
                    }
                }
            }
            Action::ReopenTab => {
                if let Some(t) = self.closed_tabs.pop() {
                    self.tabs.push(t);
                    // switch_tab enregistre l'onglet actif puis charge le rouvert
                    self.switch_tab(self.tabs.len() - 1);
                }
            }
            Action::MoveTab(from, to) => self.move_tab(from, to),
            Action::SwitchTab(i) => self.switch_tab(i),
            Action::SetSelection(v) => {
                self.multi = v.iter().cloned().collect();
                if self.selected.as_ref().map_or(true, |p| !self.multi.contains(p)) {
                    self.selected = v.first().cloned();
                    self.refresh_preview();
                }
            }
            Action::Open(p) => self.open(p),
            Action::OpenExternal(p) => self.open_file(&p),
            Action::Navigate(p) => self.navigate(p),
            Action::Back => self.go_back(),
            Action::Forward => self.go_forward(),
            Action::Up => self.go_up(),
            Action::Refresh => {
                ctx.forget_all_images();
                self.reload();
                self.info(t!("Dossier actualisé"));
            }
            Action::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                // Même réglage que Nautilus et les sélecteurs de fichiers GTK
                if self.prefs.gnome.is_some() {
                    self.gs.show_hidden = self.show_hidden;
                    gnome::write(
                        "org.gtk.gtk4.Settings.FileChooser",
                        "show-hidden",
                        if self.show_hidden { "true" } else { "false" },
                    );
                } else {
                    self.settings.show_hidden = self.show_hidden;
                    self.save_settings();
                }
                self.reload();
            }
            Action::ToggleView => {
                let next = match self.view {
                    ViewMode::List => ViewMode::Grid,
                    ViewMode::Grid => ViewMode::Columns,
                    ViewMode::Columns => ViewMode::List,
                };
                self.set_view(next);
            }
            Action::SetView(v) => self.set_view(v),
            Action::GridZoom(d) => {
                let i = zoom_index(self.grid_icon_px()) as i32 + d;
                self.set_grid_zoom(GRID_ZOOM[i.clamp(0, GRID_ZOOM.len() as i32 - 1) as usize]);
            }
            Action::GridZoomSet(i) => self.set_grid_zoom(GRID_ZOOM[i.min(GRID_ZOOM.len() - 1)]),
            Action::GridZoomReset => {
                self.settings.grid_icon = 0;
                self.scroll_to_selected = true;
            }
            Action::ColumnSelect(dir, item) => {
                if dir != self.current {
                    self.navigate(dir);
                }
                self.select_if_present(item);
            }
            Action::ColumnEnter => {
                if let Some(p) = self.selected_entry().filter(|e| e.is_dir).map(|e| e.path.clone()) {
                    self.open(p);
                    // Comme le Finder : le premier élément de la nouvelle colonne est sélectionné
                    if self.loading.is_some() {
                        self.pending_select = Some(PendingSelect::First);
                    } else if let Some(&i) = self.visible().first() {
                        let first = self.entries[i].path.clone();
                        self.select(first);
                        self.scroll_to_selected = true;
                    }
                }
            }
            Action::TogglePreview => self.show_preview = !self.show_preview,
            Action::ToggleSortBar => {
                self.settings.sort_bar = !self.settings.sort_bar;
                self.save_settings();
            }
            Action::SortBy(s) => self.set_sort(|c| c.click(s)),
            Action::SortAdd(s) => self.set_sort(|c| c.add(s)),
            Action::SortToggle(i) => self.set_sort(|c| c.toggle(i)),
            Action::SortSet(i, s) => self.set_sort(|c| c.set(i, s)),
            Action::SortRemove(i) => self.set_sort(|c| c.remove(i)),
            Action::SortReset => {
                // Retour au tri de GNOME Fichiers : Arbora suit de nouveau ses réglages
                let g = self.gs.clone();
                self.sort = nautilus_sort(&g);
                self.settings.sort.clear();
                crate::sorting::set_dirs_by_name(false);
                self.settings.dirs_by_name = false;
                self.save_settings();
                self.sort_entries();
                for v in self.col_cache.values_mut() {
                    sort_list(v, &self.sort, self.gs.dirs_first);
                }
            }
            Action::DirsByName(on) => {
                crate::sorting::set_dirs_by_name(on);
                self.settings.dirs_by_name = on;
                self.save_settings();
                self.sort_entries();
                for v in self.col_cache.values_mut() {
                    sort_list(v, &self.sort, self.gs.dirs_first);
                }
            }
            Action::NameOrder(windows) => {
                crate::natural::set_windows_order(windows);
                self.settings.name_order = if windows { "windows" } else { "gnome" }.to_string();
                self.save_settings();
                self.sort_entries();
                for v in self.col_cache.values_mut() {
                    sort_list(v, &self.sort, self.gs.dirs_first);
                }
            }
            Action::StartRename(p) => {
                let name = name_of(&p);
                self.rename = Some(RenameDialog { path: p, name, focus: true });
            }
            Action::Trash(p) => {
                if self.settings.confirm_trash && !self.in_trash() && !std::mem::take(&mut self.trash_confirmed) {
                    self.confirm_trash = Some(p);
                    return;
                }
                let paths = self.targets(&p);
                if self.in_trash() {
                    self.confirm_delete = Some(paths);
                } else {
                    let mut done = 0;
                    let mut in_trash = Vec::new();
                    for t in &paths {
                        match fs_ops::move_to_trash(t) {
                            Ok(w) => {
                                done += 1;
                                in_trash.extend(w);
                            }
                            Err(e) => self.error(tf!("Impossible de mettre « {} » à la corbeille : {}", name_of(t), e)),
                        }
                    }
                    let before = self.favorites.len();
                    self.favorites.retain(|f| !paths.iter().any(|t| f.starts_with(t)));
                    if self.favorites.len() != before {
                        let _ = favorites::save(&self.favorites);
                    }
                    if !in_trash.is_empty() {
                        self.push_undo(ops::Undo::Trashed(in_trash));
                    }
                    if done > 0 {
                        self.selected = None;
                        self.multi.clear();
                        self.reload();
                        self.info(if done == 1 {
                            tf!("« {} » a été mis à la corbeille", name_of(&paths[0]))
                        } else {
                            tf!("{} éléments mis à la corbeille", done)
                        });
                    }
                }
            }
            Action::NewFile(k) => {
                if self.in_trash() || self.is_virtual() {
                    self.error(t!("Impossible de créer un élément dans la corbeille"));
                } else {
                    self.new_dialog = Some(NewDialog {
                        kind: k,
                        name: k.default_name().to_string(),
                        content: String::new(),
                        focus: true,
                    });
                }
            }
            Action::Copy(p) | Action::Cut(p) => {
                let cut = matches!(a_kind, 1);
                let paths = self.targets(&p);
                ctx.copy_text(paths.iter().map(|x| x.display().to_string()).collect::<Vec<_>>().join("\n"));
                self.info(match (paths.len(), cut) {
                    (1, true) => tf!("« {} » coupé", name_of(&paths[0])),
                    (1, false) => tf!("« {} » copié", name_of(&paths[0])),
                    (n, true) => tf!("{} éléments coupés", n),
                    (n, false) => tf!("{} éléments copiés", n),
                });
                self.clipboard = Some(Clip { paths, cut });
            }
            Action::Paste => self.paste(),
            Action::Duplicate(first) => {
                let items: Vec<(PathBuf, PathBuf)> = self
                    .targets(&first)
                    .into_iter()
                    .map(|p| {
                        let parent = p.parent().map(Path::to_path_buf).unwrap_or_else(|| self.current.clone());
                        let d = fs_ops::unique_path(&parent, &name_of(&p));
                        (p, d)
                    })
                    .collect();
                self.start_items(ops::OpKind::Copy, items, true);
            }
            Action::CopyPath(p) => {
                ctx.copy_text(p.display().to_string());
                self.info(t!("Chemin copié dans le presse-papiers"));
            }
            Action::QuickLook => {
                if self.quicklook {
                    self.quicklook = false;
                } else if self.selected.is_some() {
                    self.quicklook = true;
                }
            }
            Action::EditPath => {
                self.path_edit = Some(self.current.display().to_string());
                self.path_edit_focus = true;
            }
            Action::FocusSearch => {
                self.searching = true;
                self.search_focus = true;
            }
            Action::MoveSelection(d) => self.move_selection(d),
            Action::ToggleSearch => {
                self.searching = !self.searching;
                if self.searching {
                    self.search_focus = true;
                } else {
                    self.search.clear();
                }
            }
            Action::ToggleDirsFirst => {
                self.gs.dirs_first = !self.gs.dirs_first;
                if self.prefs.gnome.is_some() {
                    gnome::write(
                        "org.gtk.gtk4.Settings.FileChooser",
                        "sort-directories-first",
                        if self.gs.dirs_first { "true" } else { "false" },
                    );
                } else {
                    self.settings.dirs_first = self.gs.dirs_first;
                    self.save_settings();
                }
                self.sort_entries();
            }
            Action::AddBookmark(p) => match add_bookmark(&p) {
                Ok(()) => {
                    self.side_dirty = true;
                    self.info(tf!("« {} » ajouté aux signets", name_of(&p)));
                }
                Err(e) => self.error(tf!("Impossible d'ajouter le signet : {}", e)),
            },
            Action::DeleteNow(p) => self.confirm_delete = Some(self.targets(&p)),
            Action::EditTags(p) => {
                let paths = self.targets(&p);
                self.tag_dialog = Some(tag_dialog_for(paths));
            }
            Action::AddTag(paths, name) => {
                if tags::is_hidden(&name) {
                    tags::set_hidden(&name, false);
                }
                let mut done = 0;
                for p in &paths {
                    let mut cur = tags::read(p);
                    if cur.iter().any(|t| tags::same(t, &name)) {
                        continue;
                    }
                    cur.push(name.clone());
                    match tags::write(p, &cur) {
                        Ok(()) => done += 1,
                        Err(e) => self.error(tf!("Impossible d'étiqueter « {} » : {}", name_of(p), e)),
                    }
                }
                if done == 1 {
                    self.info(tf!("« {} » : étiquette « {} » ajoutée", name_of(&paths[0]), name));
                } else if done > 1 {
                    self.info(tf!("Étiquette « {} » ajoutée à {} éléments", name, done));
                }
                self.after_tags_change();
            }
            Action::TagColor(name, c) => tags::set_color(&name, c),
            Action::DeleteTag(name) => {
                self.tag_mgr = Some(MgrStep::Confirm(Box::new(tag_confirm(tags::TagOp::Delete(name), false))));
            }
            Action::RenameTag(name) => {
                self.tag_mgr = Some(MgrStep::Rename { to: name.clone(), from: name, focus: true });
            }
            Action::HideTag(name, hide) => {
                tags::set_hidden(&name, hide);
                if hide {
                    self.info(tf!("Étiquette « {} » masquée", name));
                }
                self.after_tags_change();
            }
            Action::ManageTags => self.tag_mgr = Some(MgrStep::List(None)),
            Action::ToggleFacet(f) => tags::toggle_collapsed(&f),
            Action::SuggestTags(p) => {
                let paths = if p.is_dir() && p == self.current { vec![p] } else { self.targets(&p) };
                self.start_suggest(paths);
            }
            Action::ExportTags => self.export_tags(),
            Action::OpenLocation(p) => {
                if let Some(dir) = p.parent().map(Path::to_path_buf) {
                    self.navigate(dir);
                    self.select_if_present(p);
                }
            }
            Action::ImportTags(p) => self.import_tags(&p),
            Action::CancelSuggest => {
                if let Some(j) = &self.suggest_job {
                    j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Action::LeaveTagView => {
                // Dernier dossier ouvert avant les vues d'étiquettes, sinon le dossier personnel
                let back = self.back.iter().rev().find(|p| !tags::is_tag_path(p) && !matches_virtual(p) && p.is_dir()).cloned();
                if let Some(p) = back.or_else(dirs::home_dir) {
                    self.navigate(p);
                }
            }
            Action::CancelTagJob => {
                if let Some(j) = &self.tag_job {
                    j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Action::ToggleStar(p) => {
                // Tous favoris : on les retire ; sinon on ajoute ceux qui manquent
                let paths = self.targets(&p);
                let all_starred = paths.iter().all(|t| self.favorites.contains(t));
                for t in &paths {
                    if self.favorites.contains(t) == all_starred {
                        favorites::toggle(&mut self.favorites, t);
                    }
                }
                let now = !all_starred;
                if let Err(e) = favorites::save(&self.favorites) {
                    self.error(tf!("Impossible d'enregistrer les favoris : {}", e));
                } else if now {
                    self.info(tf!("« {} » ajouté aux favoris", name_of(&p)));
                } else {
                    self.info(tf!("« {} » retiré des favoris", name_of(&p)));
                }
                if self.current == starred_path() {
                    self.reload();
                }
            }
            Action::Mount(uri) => self.start_mount(uri, None),
            Action::Connect(uri) => {
                let saved = uri.as_ref().and_then(|u| self.servers.iter().find(|s| s.uri() == *u).cloned());
                let server = saved.clone().or_else(|| uri.as_deref().and_then(network::Server::from_uri)).unwrap_or_default();
                self.connect = Some(ConnectDialog {
                    port: server.port.map(|p| p.to_string()).unwrap_or_default(),
                    password: String::new(),
                    anonymous: false,
                    save: true,
                    remember: network::keyring_available(),
                    editing: saved.map(|s| s.uri()),
                    focus: true,
                    server,
                });
            }
            Action::SpAdd => self.sp_dialog = Some(SpDialog::new()),
            Action::SpEdit(name) => {
                if let Some(d) = self.sp_drives.iter().find(|d| d.name == name) {
                    self.sp_dialog = Some(SpDialog::edit(d));
                }
            }
            Action::SpMount(name) => {
                if let Some(d) = self.sp_drives.iter().find(|d| d.name == name).cloned() {
                    self.sp_mount(d, true);
                }
            }
            Action::SpUnmount(name) => self.sp_unmount(&name, false, false),
            Action::SpDelete(name) => self.sp_delete = Some(name),
            Action::CmLock(mount) => self.cm_lock(mount, false),
            Action::EditText(p) => self.open_editor(&p),
            Action::SpAuto(name) => self.sp_toggle_auto(&name),
            Action::ForgetServer(uri) => {
                if let Some(i) = self.servers.iter().position(|s| s.uri() == uri) {
                    let s = self.servers.remove(i);
                    let user = s.user.clone();
                    std::thread::spawn(move || network::forget_password(&uri, &user));
                    self.save_servers();
                    self.info(tf!("« {} » retiré de la liste", s.display()));
                    if self.current == network_path() {
                        self.reload();
                    }
                }
            }
            Action::Unmount(p) => match network::unmount(&p) {
                Ok(()) => {
                    self.side_dirty = true;
                    if self.current.starts_with(&p) {
                        self.navigate(network_path());
                    } else if self.current == network_path() {
                        self.reload();
                    }
                    self.info(t!("Partage déconnecté"));
                }
                Err(e) => self.error(tf!("Impossible de déconnecter : {}", e)),
            },
            Action::MakeDefault => match desktop::install_as_default() {
                Ok(()) => {
                    self.is_default = true;
                    self.info(t!("Arbora ouvre désormais les dossiers par défaut"));
                }
                Err(e) => self.error(tf!("Impossible de modifier le réglage : {}", e)),
            },
            Action::RestoreDefault => match desktop::restore_default(desktop::original_manager(self.desktop)) {
                Ok(()) => {
                    self.is_default = false;
                    self.info(t!("Le gestionnaire de fichiers d'origine est rétabli"));
                }
                Err(e) => self.error(tf!("Impossible de modifier le réglage : {}", e)),
            },
            Action::PdfPage(n) => self.request_preview(n),
            Action::SelectFirst => self.select_index(false),
            Action::SelectLast => self.select_index(true),
        }
    }

    // -----------------------------------------------------------------------
    // Clavier
    // -----------------------------------------------------------------------

    fn handle_keys(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        // Saisie dans l'éditeur de texte : les touches sont pour lui
        if self.editor_focus {
            return;
        }
        struct K {
            esc: bool,
            space: bool,
            enter: bool,
            f2: bool,
            f5: bool,
            prefs: bool,
            f9: bool,
            del: bool,
            back: bool,
            fwd: bool,
            up_dir: bool,
            up: bool,
            down: bool,
            left: bool,
            right: bool,
            home: bool,
            end: bool,
            hidden: bool,
            new_file: bool,
            new_folder: bool,
            path: bool,
            find: bool,
            copy: bool,
            cut: bool,
            paste: bool,
            view: Option<ViewMode>,
            /// Ctrl+plus (+1), Ctrl+moins (-1)
            zoom: i32,
            zoom_reset: bool,
            page_up: bool,
            page_down: bool,
            all: bool,
            props: bool,
            shift_del: bool,
            bookmark: bool,
            undo: bool,
            new_tab: bool,
            reopen_tab: bool,
            goto_tab: Option<usize>,
            close_tab: bool,
            next_tab: bool,
            prev_tab: bool,
        }
        let k = ctx.input(|i| {
            let m = i.modifiers;
            let p = |key| i.key_pressed(key);
            K {
                esc: p(Key::Escape),
                space: p(Key::Space),
                enter: p(Key::Enter),
                f2: p(Key::F2),
                f5: p(Key::F5),
                prefs: m.command && p(Key::Comma),
                f9: p(Key::F9),
                del: p(Key::Delete),
                back: (m.alt && p(Key::ArrowLeft)) || p(Key::Backspace),
                fwd: m.alt && p(Key::ArrowRight),
                up_dir: m.alt && p(Key::ArrowUp),
                up: !m.alt && p(Key::ArrowUp),
                down: !m.alt && p(Key::ArrowDown),
                left: !m.alt && p(Key::ArrowLeft),
                right: !m.alt && p(Key::ArrowRight),
                home: p(Key::Home),
                end: p(Key::End),
                hidden: m.command && p(Key::H),
                new_file: m.command && !m.shift && p(Key::N),
                new_folder: m.command && m.shift && p(Key::N),
                path: m.command && p(Key::L),
                find: m.command && p(Key::F),
                copy: i.events.iter().any(|e| matches!(e, egui::Event::Copy))
                    || (m.command && p(Key::C)),
                cut: i.events.iter().any(|e| matches!(e, egui::Event::Cut))
                    || (m.command && p(Key::X)),
                paste: i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))
                    || (m.command && p(Key::V)),
                // Ctrl+1 liste, Ctrl+2 grille (comme Nautilus), Ctrl+3 colonnes
                zoom: if !m.command {
                    0
                } else if p(Key::Plus) || p(Key::Equals) {
                    1
                } else if p(Key::Minus) {
                    -1
                } else {
                    0
                },
                zoom_reset: m.command && p(Key::Num0),
                view: if !m.command || m.shift {
                    None
                } else if p(Key::Num1) {
                    Some(ViewMode::List)
                } else if p(Key::Num2) {
                    Some(ViewMode::Grid)
                } else if p(Key::Num3) {
                    Some(ViewMode::Columns)
                } else {
                    None
                },
                page_up: !m.command && p(Key::PageUp),
                page_down: !m.command && p(Key::PageDown),
                all: m.command && p(Key::A),
                props: m.alt && p(Key::Enter),
                shift_del: m.shift && p(Key::Delete),
                bookmark: m.command && p(Key::D),
                undo: m.command && !m.shift && p(Key::Z),
                new_tab: m.command && !m.shift && p(Key::T),
                reopen_tab: m.command && m.shift && p(Key::T),
                // Alt+1 à Alt+9 : aller à l'onglet n
                goto_tab: if m.alt {
                    [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9]
                        .iter()
                        .position(|k| p(*k))
                } else {
                    None
                },
                close_tab: m.command && p(Key::W),
                next_tab: m.command && ((p(Key::Tab) && !m.shift) || p(Key::PageDown)),
                prev_tab: m.command && ((p(Key::Tab) && m.shift) || p(Key::PageUp)),
            }
        });

        let dialog_open =
            self.new_dialog.is_some()
                || self.rename.is_some()
                || self.conflicts.is_some()
                || self.tag_dialog.is_some()
                || self.tag_mgr.is_some()
                || self.suggest_review.is_some()
                || self.confirm_delete.is_some()
                || self.cred_dialog.is_some()
                || self.connect.is_some()
                || self.open_dialog.is_some()
                || self.props.is_some()
                || self.compress.is_some()
                || self.pick.is_some()
                || self.bm_rename.is_some()
                || self.confirm_empty
                || self.prefs_win.is_some()
                || self.confirm_trash.is_some();
        if dialog_open {
            if k.esc {
                self.new_dialog = None;
                self.rename = None;
                self.confirm_delete = None;
                self.cred_dialog = None;
                self.connect = None;
                self.open_dialog = None;
                self.props = None;
                self.compress = None;
                self.tag_dialog = None;
                self.close_tag_manager();
                self.suggest_review = None;
                self.pick = None;
                self.bm_rename = None;
                self.confirm_empty = false;
                self.prefs_win = None;
                self.confirm_trash = None;
            }
            return;
        }
        if k.new_tab {
            actions.push(Action::NewTab(self.current.clone()));
        }
        if k.reopen_tab {
            actions.push(Action::ReopenTab);
        }
        if let Some(i) = k.goto_tab.filter(|i| *i < self.tabs.len()) {
            actions.push(Action::SwitchTab(i));
        }
        if k.prefs {
            actions.push(Action::OpenPreferences);
        }
        if k.close_tab && self.tabs.len() > 1 {
            actions.push(Action::CloseTab(self.tab));
        }
        if self.tabs.len() > 1 && (k.next_tab || k.prev_tab) {
            let n = self.tabs.len();
            let to = if k.next_tab { (self.tab + 1) % n } else { (self.tab + n - 1) % n };
            actions.push(Action::SwitchTab(to));
        }
        let focused = ctx.memory(|m| m.focused());
        let typing = self.path_edit.is_some()
            || (focused.is_some() && (focused == Some(search_id()) || focused == Some(server_id())));
        if typing {
            // Saisie en cours dans la recherche ou la barre d'adresse
            if k.esc {
                if self.path_edit.is_some() {
                    self.path_edit = None;
                } else {
                    self.search.clear();
                    self.searching = false;
                    ctx.memory_mut(|m| m.surrender_focus(search_id()));
                }
            }
            return;
        }

        if k.esc && (self.dragging.is_some() || self.lasso.is_some()) {
            self.dragging = None;
            self.drop_target = None;
            self.lasso = None;
            return;
        }
        if k.esc {
            if self.quicklook {
                self.quicklook = false;
            } else if self.searching || !self.search.is_empty() {
                self.search.clear();
                self.searching = false;
            } else if let Some(clip) = self.clipboard.take() {
                // Échap après Ctrl+C ou Ctrl+X : on renonce au collage, les pastilles
                // disparaissent. La sélection reste ; un second Échap la retire.
                self.info(if clip.cut { t!("Couper annulé") } else { t!("Copier annulé") });
            } else {
                actions.push(Action::Deselect);
            }
        }
        // Frappe dans la liste : la recherche s'ouvre avec ce qui est tapé, comme dans
        // GNOME Fichiers. Les raccourcis (Ctrl, Alt) ne comptent pas, et l'espace seul
        // reste l'aperçu rapide.
        // Un autre champ de saisie a la main (étiquettes, renommage…) : il garde la frappe
        let other_field = ctx.wants_keyboard_input();
        let typed: String = ctx.input(|i| {
            if other_field || i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt {
                return String::new();
            }
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Text(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect::<String>()
                .chars()
                .filter(|c| !c.is_control())
                .collect()
        });
        if !typed.trim().is_empty() {
            self.quicklook = false;
            self.searching = true;
            self.search.push_str(&typed);
            self.search_focus = true;
            return;
        }
        if k.space {
            actions.push(Action::QuickLook);
        }
        if k.back {
            actions.push(Action::Back);
        }
        if k.fwd {
            actions.push(Action::Forward);
        }
        if k.up_dir {
            actions.push(Action::Up);
        }
        let step = if self.view == ViewMode::Grid { self.grid_cols as isize } else { 1 };
        if k.down {
            actions.push(Action::MoveSelection(step));
        }
        if k.up {
            actions.push(Action::MoveSelection(-step));
        }
        match self.view {
            ViewMode::Grid => {
                if k.right {
                    actions.push(Action::MoveSelection(1));
                }
                if k.left {
                    actions.push(Action::MoveSelection(-1));
                }
            }
            // Colonnes : droite entre dans le dossier, gauche revient à la colonne
            // précédente en gardant sélectionné le dossier d'où l'on vient
            ViewMode::Columns => {
                if k.right {
                    actions.push(Action::ColumnEnter);
                }
                if k.left {
                    actions.push(Action::Up);
                }
            }
            ViewMode::List => {}
        }
        if k.home {
            actions.push(Action::SelectFirst);
        }
        if k.end {
            actions.push(Action::SelectLast);
        }
        if k.f5 {
            actions.push(Action::Refresh);
        }
        if k.f9 {
            actions.push(Action::TogglePreview);
        }
        if k.hidden {
            actions.push(Action::ToggleHidden);
        }
        if let Some(v) = k.view {
            actions.push(Action::SetView(v));
        }
        // Taille des icônes : seulement en grille (la liste et les colonnes gardent
        // leurs lignes compactes)
        if self.view == ViewMode::Grid {
            if k.zoom != 0 {
                actions.push(Action::GridZoom(k.zoom));
            }
            if k.zoom_reset {
                actions.push(Action::GridZoomReset);
            }
        }
        if k.new_folder {
            actions.push(Action::NewFile(NewKind::Folder));
        } else if k.new_file {
            actions.push(Action::NewFile(NewKind::Text));
        }
        if k.path {
            actions.push(Action::EditPath);
        }
        if k.find {
            actions.push(Action::FocusSearch);
        }
        if k.all {
            actions.push(Action::SelectAll);
        }
        if k.props {
            let target = self.selected.clone().unwrap_or_else(|| self.current.clone());
            actions.push(Action::Properties(target));
        }
        if k.bookmark && !self.is_virtual() {
            actions.push(Action::AddBookmark(self.current.clone()));
        }
        if k.paste {
            actions.push(Action::Paste);
        }
        if k.undo {
            actions.push(Action::Undo);
        }
        if let Some((page, pages)) = self.preview.as_ref().and_then(|p| p.sub_pages()) {
            if k.page_down && page + 1 < pages {
                actions.push(Action::PdfPage(page + 1));
            }
            if k.page_up && page > 0 {
                actions.push(Action::PdfPage(page - 1));
            }
        }
        if let Some(p) = self.selected.clone() {
            if k.enter && !k.props {
                actions.push(Action::OpenSelection(p.clone()));
            }
            if k.shift_del {
                actions.push(Action::DeleteNow(p.clone()));
            }
            if k.f2 {
                actions.push(Action::StartRename(p.clone()));
            }
            if k.del && !k.shift_del {
                actions.push(Action::Trash(p.clone()));
            }
            if k.copy {
                actions.push(Action::Copy(p.clone()));
            }
            if k.cut {
                actions.push(Action::Cut(p));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Barre d'outils
    // -----------------------------------------------------------------------

    fn toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let in_trash = self.in_trash();
        let is_virtual = self.is_virtual();
        let crumbs = self.crumbs();
        let pal = self.palette;
        let csd = self.csd;
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        let right_buttons = if csd { self.gs.buttons.right.clone() } else { Vec::new() };
        let can_paste = self.clipboard.is_some() && !in_trash && !is_virtual;
        let current = self.current.clone();

        // Zone vide de la barre : déplacer la fenêtre, double-clic pour l'agrandir
        if csd {
            let bg = ui.interact(ui.max_rect(), ui.id().with("deplacer_fenetre"), Sense::click_and_drag());
            if bg.drag_started() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if bg.double_clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            }
        }
        flat_buttons(ui, pal);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if self
                .icons
                .button(ui, "go-previous-symbolic", "⬅", !self.back.is_empty(), false)
                .on_hover_text(t!("Précédent (Alt+←)"))
                .clicked()
            {
                actions.push(Action::Back);
            }
            if self
                .icons
                .button(ui, "go-next-symbolic", "➡", !self.forward.is_empty(), false)
                .on_hover_text(t!("Suivant (Alt+→)"))
                .clicked()
            {
                actions.push(Action::Forward);
            }
            ui.add_space(4.0);

            // Pastille du chemin (ou champ de recherche), qui prend la place disponible
            // Place laissée à droite (boutons, tri, boutons de la fenêtre) : largeur
            // mesurée à l'image précédente, pour que rien ne sorte de la fenêtre quand
            // on ajoute un bouton ; estimation au premier affichage
            let right_w = if self.toolbar_right_w > 0.0 {
                self.toolbar_right_w + 8.0
            } else {
                3.0 * 38.0 + right_buttons.len() as f32 * 34.0 + 24.0
            };
            let pill_left = ui.cursor().left();
            let pill_right = pill_left + (ui.available_width() - right_w).max(160.0);
            let bg_idx = ui.painter().add(egui::Shape::Noop);
            ui.add_space(10.0);
            if self.searching {
                self.icons.paint_symbolic(
                    ui,
                    Rect::from_center_size(pos2(ui.cursor().left() + 8.0, ui.max_rect().center().y), vec2(16.0, 16.0)),
                    "edit-find-symbolic",
                    "🔍",
                    ui.visuals().weak_text_color(),
                );
                ui.add_space(22.0);
                // Portée à droite du champ : « Ce dossier », « Sous-dossiers », « Partout »,
                // précédée du nombre de résultats pendant et après une recherche
                let scope = self.search_scope();
                let scope_w = 300.0;
                let w = (pill_right - ui.cursor().left() - 12.0 - scope_w).max(60.0);
                let hint = match scope {
                    search::Scope::Folder => t!("Rechercher dans ce dossier"),
                    search::Scope::Sub => t!("Rechercher dans ce dossier et ses sous-dossiers"),
                    search::Scope::All => t!("Rechercher partout"),
                };
                let r = ui.add(egui::TextEdit::singleline(&mut self.search).id(search_id()).frame(false).hint_text(hint).desired_width(w));
                if self.search_focus {
                    r.request_focus();
                    self.search_focus = false;
                    // Curseur à la fin : la frappe continue après les lettres déjà tapées
                    let mut st = egui::TextEdit::load_state(ui.ctx(), search_id()).unwrap_or_default();
                    let end = egui::text::CCursor::new(self.search.chars().count());
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                    egui::TextEdit::store_state(ui.ctx(), search_id(), st);
                }
                if let (Some(run), true) = (&self.search_run, search::is_search_path(&current)) {
                    let n = self.entries.len();
                    let seen = run.seen.load(std::sync::atomic::Ordering::Relaxed);
                    if !run.finished {
                        ui.spinner().on_hover_text(tf!("{} éléments parcourus", seen));
                    }
                    let text = if n >= search::MAX_RESULTS { tf!("{} résultats (limite)", n) } else { tf!("{} résultats", n) };
                    ui.label(RichText::new(text).weak().small()).on_hover_text(tf!("{} éléments parcourus", seen));
                }
                let mut chosen = None;
                for (s, label, tip) in [
                    (search::Scope::Folder, t!("Ce dossier"), t!("Filtre le dossier affiché")),
                    (search::Scope::Sub, t!("Sous-dossiers"), t!("Le dossier affiché et tout son contenu")),
                    (search::Scope::All, t!("Partout"), t!("Les dossiers choisis dans les Préférences")),
                ] {
                    if ui.selectable_label(scope == s, RichText::new(label).small()).on_hover_text(tip).clicked() {
                        chosen = Some(s);
                    }
                }
                if let Some(s) = chosen {
                    self.set_search_scope(s);
                }
            } else {
                path_bar(
                    ui,
                    &mut self.path_edit,
                    &mut self.path_edit_focus,
                    crumbs,
                    actions,
                    &self.icons,
                    pill_right - 40.0,
                );
                let gap = (pill_right - 34.0 - ui.cursor().left()).max(0.0);
                ui.add_space(gap);
                if !is_virtual {
                    let term = self.terminal.as_ref().map(|t| t.name.clone());
                    let undo = self.undo.last().map(|u| u.describe());
                    self.icons.menu(ui, "view-more-symbolic", "⋮", |ui| {
                        menu_style(ui);
                        if mitem(ui, t!("Nouvel onglet"), t!("Ctrl+T"), true) {
                            actions.push(Action::NewTab(current.clone()));
                        }
                        let label = match &undo {
                            Some(d) => tf!("Annuler ({})", d),
                            None => t!("Annuler").to_string(),
                        };
                        if mitem(ui, &label, t!("Ctrl+Z"), undo.is_some()) {
                            actions.push(Action::Undo);
                        }
                        msep(ui);
                        background_menu(ui, &current, can_paste, in_trash, term.as_deref(), actions);
                    });
                }
            }
            let y = ui.max_rect().center().y;
            let pill = Rect::from_min_max(pos2(pill_left, y - 17.0), pos2(pill_right, y + 17.0));
            let fill = if matches!(pal.desktop, Desktop::Gnome | Desktop::OtherLinux) {
                pal.text.gamma_multiply(0.08)
            } else {
                pal.entry
            };
            ui.painter().set(bg_idx, egui::Shape::rect_filled(pill, pal.radius + 2.0, fill));
            ui.add_space((pill_right - ui.cursor().left() + 6.0).max(0.0));

            // Comme Nautilus : recherche, puis sélecteur de vue (un bouton et son menu
            // collés), puis boutons de la fenêtre. Le reste est dans les menus.
            let right_start = ui.cursor().left();
            if self
                .icons
                .button(ui, "edit-find-symbolic", "🔍", true, self.searching)
                .on_hover_text(t!("Rechercher (Ctrl+F)"))
                .clicked()
            {
                actions.push(Action::ToggleSearch);
            }
            ui.spacing_mut().item_spacing.x = 1.0;
            // Le bouton montre la vue vers laquelle il bascule : liste ↔ grille
            let (next, icon, fallback, tip) = if self.view == ViewMode::Grid {
                (ViewMode::List, "view-list-symbolic", "☰", t!("Liste (Ctrl+1)"))
            } else {
                (ViewMode::Grid, "view-grid-symbolic", "⊞", t!("Grille (Ctrl+2)"))
            };
            if self.icons.button(ui, icon, fallback, true, false).on_hover_text(tip).clicked() {
                actions.push(Action::SetView(next));
            }
            let chain = self.sort.clone();
            let (show_preview, sort_bar) = (self.show_preview, self.settings.sort_bar);
            let tip = t!("Vue, taille des icônes et tri");
            self.icons.menu_chevron(ui, |ui| {
                ui.set_min_width(240.0);
                ui.label(RichText::new(t!("Vue")).weak());
                for (v, label) in [(ViewMode::List, t!("Liste")), (ViewMode::Grid, t!("Grille")), (ViewMode::Columns, t!("Colonnes"))] {
                    if ui.radio(self.view == v, label).clicked() {
                        actions.push(Action::SetView(v));
                        ui.close_menu();
                    }
                }
                let mut p = show_preview;
                if ui.checkbox(&mut p, t!("Panneau d'aperçu (F9)")).changed() {
                    actions.push(Action::TogglePreview);
                    ui.close_menu();
                }
                if self.view == ViewMode::Grid {
                    ui.add_space(4.0);
                    ui.label(RichText::new(t!("Taille des icônes")).weak());
                    let px = self.grid_icon_px();
                    let mut idx = zoom_index(px);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(idx > 0, egui::Button::new(" − ")).on_hover_text(t!("Réduire (Ctrl+moins)")).clicked() {
                            actions.push(Action::GridZoom(-1));
                        }
                        let slider = egui::Slider::new(&mut idx, 0..=GRID_ZOOM.len() - 1).show_value(false);
                        if ui.add(slider).changed() {
                            actions.push(Action::GridZoomSet(idx));
                        }
                        if ui.add_enabled(idx + 1 < GRID_ZOOM.len(), egui::Button::new(" + ")).on_hover_text(t!("Agrandir (Ctrl+plus)")).clicked() {
                            actions.push(Action::GridZoom(1));
                        }
                        ui.label(RichText::new(format!("{} px", px as u32)).weak());
                    });
                    if self.settings.grid_icon > 0 && ui.button(t!("Taille par défaut (Ctrl+0)")).clicked() {
                        actions.push(Action::GridZoomReset);
                    }
                }
                ui.separator();
                ui.label(RichText::new(t!("Trier")).weak());
                for s in SortBy::ALL {
                    let pos = chain.position(s);
                    let text = sort_label(s, pos, chain.levels().len());
                    if ui.selectable_label(pos.is_some(), text).clicked() {
                        let shift = ui.input(|i| i.modifiers.shift);
                        actions.push(if shift { Action::SortAdd(s) } else { Action::SortBy(s) });
                        ui.close_menu();
                    }
                }
                // Critères par défaut du système (coché tant qu'aucun tri n'est choisi ici)
                let (reset, reset_tip) = if cfg!(windows) {
                    (t!("Tri par défaut"), t!("Revenir au tri par nom"))
                } else {
                    (t!("Tri de GNOME Fichiers"), t!("Revenir au tri choisi dans GNOME Fichiers"))
                };
                if ui.selectable_label(self.settings.sort.is_empty() && !self.settings.dirs_by_name, reset).on_hover_text(reset_tip).clicked() {
                    actions.push(Action::SortReset);
                    ui.close_menu();
                }
                // Dossiers toujours par nom, fichiers selon le tri choisi
                let by_name = crate::sorting::dirs_by_name();
                if ui
                    .selectable_label(by_name, t!("Dossiers toujours par nom"))
                    .on_hover_text(t!("Les dossiers restent en tête, de A à Z ; seuls les fichiers suivent le tri choisi"))
                    .clicked()
                {
                    actions.push(Action::DirsByName(!by_name));
                    ui.close_menu();
                }
                if ui
                    .button(t!("Dossiers par nom, fichiers récents en haut"))
                    .on_hover_text(t!("Les dossiers de A à Z, puis les fichiers du plus récent au plus ancien"))
                    .clicked()
                {
                    if !by_name {
                        actions.push(Action::DirsByName(true));
                    }
                    if chain.levels() != SortChain::single(SortBy::Modified).levels() {
                        if chain.primary().by == SortBy::Modified {
                            // Date déjà premier critère : on remet la chaîne à « date ↓ »
                            actions.push(Action::SortBy(SortBy::Name));
                        }
                        actions.push(Action::SortBy(SortBy::Modified));
                    }
                    ui.close_menu();
                }
                // Ordre des noms : GNOME Fichiers ou Explorateur de Windows
                ui.separator();
                ui.label(RichText::new(t!("Ordre des noms")).weak());
                let win = crate::natural::windows_order();
                if ui
                    .selectable_label(!win, t!("Comme GNOME Fichiers"))
                    .on_hover_text(t!("« rapport.pdf » avant « rapport (2).pdf » ; la ponctuation est ignorée"))
                    .clicked()
                {
                    actions.push(Action::NameOrder(false));
                    ui.close_menu();
                }
                if ui
                    .selectable_label(win, t!("Comme l'Explorateur Windows"))
                    .on_hover_text(t!("Signes, puis chiffres, puis lettres : « _brouillon » et « 2024 » avant « avril »"))
                    .clicked()
                {
                    actions.push(Action::NameOrder(true));
                    ui.close_menu();
                }
                if self.view != ViewMode::List {
                    let mut b = sort_bar;
                    if ui.checkbox(&mut b, t!("Barre de tri")).changed() {
                        actions.push(Action::ToggleSortBar);
                        ui.close_menu();
                    }
                }
                ui.separator();
                ui.label(RichText::new(t!("Maj+clic : ajouter comme critère suivant")).weak().small());
            })
            .on_hover_text(tip);
            ui.spacing_mut().item_spacing.x = 6.0;
            if !right_buttons.is_empty() {
                ui.add_space(8.0);
                window_buttons(ui, &self.icons, &right_buttons, maximized);
            }
            let w = ui.cursor().left() - right_start;
            if (w - self.toolbar_right_w).abs() > 0.5 {
                self.toolbar_right_w = w;
                ui.ctx().request_repaint();
            }
        });
    }

    /// Barre de tri de la vue grille : la chaîne des critères, modifiable.
    /// « Trier par [Type ↑] puis [Date ↓] puis [Nom ↑] [+] ». Clic sur la flèche :
    /// inverser le sens ; ✕ : retirer le critère ; + : ajouter un critère.
    fn sort_bar(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let levels = self.sort.levels().to_vec();
        let unused = self.sort.unused();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.label(RichText::new(t!("Trier par")).weak());
            for (i, l) in levels.iter().enumerate() {
                if i > 0 {
                    ui.label(RichText::new(t!("puis")).weak());
                }
                egui::ComboBox::from_id_salt(("tri", i)).selected_text(l.by.label()).width(78.0).show_ui(ui, |ui| {
                    for s in SortBy::ALL {
                        if ui.selectable_label(l.by == s, s.label()).clicked() {
                            actions.push(Action::SortSet(i, s));
                        }
                    }
                });
                let arrow = if l.asc { "↑" } else { "↓" };
                let tip = if l.asc { t!("Croissant : cliquer pour inverser") } else { t!("Décroissant : cliquer pour inverser") };
                if ui.small_button(arrow).on_hover_text(tip).clicked() {
                    actions.push(Action::SortToggle(i));
                }
                if levels.len() > 1 && ui.small_button("✕").on_hover_text(t!("Retirer ce critère")).clicked() {
                    actions.push(Action::SortRemove(i));
                }
            }
            if !unused.is_empty() {
                let _ = ui.menu_button("+", |ui| {
                    ui.label(RichText::new(t!("Puis par")).weak());
                    for s in &unused {
                        if ui.button(s.label()).clicked() {
                            actions.push(Action::SortAdd(*s));
                            ui.close_menu();
                        }
                    }
                })
                .response
                .on_hover_text(t!("Ajouter un critère de tri"));
            }
        });
        ui.add_space(2.0);
    }

    fn crumbs(&self) -> Vec<(String, PathBuf)> {
        if search::is_search_path(&self.current) {
            return vec![(tf!("Recherche : « {} »", short_middle(self.search.trim(), 40)), self.current.clone())];
        }
        if let Some(name) = tags::tag_of_path(&self.current) {
            return vec![(name, self.current.clone())];
        }
        if self.current == recent_path() {
            return vec![(t!("Récents").into(), recent_path())];
        }
        if self.current == starred_path() {
            return vec![(t!("Favoris").into(), starred_path())];
        }
        if self.current == network_path() {
            return vec![(t!("Réseau").into(), network_path())];
        }
        let home = dirs::home_dir().filter(|h| self.current.starts_with(h));
        let trash = fs_ops::trash_files_dir().filter(|t| self.current.starts_with(t));
        let (label, start): (String, PathBuf) = if let Some(t) = trash {
            (t!("Corbeille").into(), t)
        } else if let Some(h) = home {
            (t!("Dossier personnel").into(), h)
        } else {
            let root = self
                .current
                .ancestors()
                .last()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.current.clone());
            let s = root.display().to_string();
            let label = if s == "/" { t!("Système").to_string() } else { s.trim_end_matches('\\').to_string() };
            (label, root)
        };
        let mut v = vec![(label, start.clone())];
        let rest = self.current.strip_prefix(&start).map(Path::to_path_buf).unwrap_or_default();
        let mut acc = start;
        for c in rest.components() {
            acc.push(c);
            v.push((c.as_os_str().to_string_lossy().into_owned(), acc.clone()));
        }
        v
    }

    // -----------------------------------------------------------------------
    // Barre latérale
    // -----------------------------------------------------------------------

    fn sidebar_header(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let csd = self.csd;
        let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
        let left_buttons = if csd { self.gs.buttons.left.clone() } else { Vec::new() };
        let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 34.0));
        let bg = ui.interact(rect, ui.id().with("entete_laterale"), Sense::click_and_drag());
        if csd {
            if bg.drag_started() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if bg.double_clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            }
        }
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            APP_NAME,
            FontId::proportional(body_size(ui)),
            ui.visuals().strong_text_color(),
        );
        let pal = self.palette;
        let show_hidden = self.show_hidden;
        let dirs_first = self.gs.dirs_first;
        let is_default = self.is_default;
        let desktop = self.desktop;
        let icons = &self.icons;
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(rect), |ui| {
            flat_buttons(ui, pal);
            ui.horizontal_centered(|ui| {
                if !left_buttons.is_empty() {
                    window_buttons(ui, icons, &left_buttons, maximized);
                    ui.add_space(4.0);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    icons.menu(ui, "open-menu-symbolic", "☰", |ui| {
                        ui.set_min_width(260.0);
                        let mut hidden = show_hidden;
                        if ui.checkbox(&mut hidden, t!("Afficher les fichiers cachés")).changed() {
                            actions.push(Action::ToggleHidden);
                            ui.close_menu();
                        }
                        let mut first = dirs_first;
                        if ui.checkbox(&mut first, t!("Dossiers avant les fichiers")).changed() {
                            actions.push(Action::ToggleDirsFirst);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button(t!("Gérer les étiquettes…")).clicked() {
                            actions.push(Action::ManageTags);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button(t!("Actualiser   F5")).clicked() {
                            actions.push(Action::Refresh);
                            ui.close_menu();
                        }
                        if ui.button(t!("Préférences   Ctrl+,")).clicked() {
                            actions.push(Action::OpenPreferences);
                            ui.close_menu();
                        }
                        if ui.button(t!("À propos")).clicked() {
                            actions.push(Action::About);
                            ui.close_menu();
                        }
                        if cfg!(target_os = "linux") {
                            ui.separator();
                            if is_default {
                                let other = if desktop == Desktop::Kde { "Dolphin" } else { "Nautilus" };
                                if ui.button(tf!("Rendre la main à {}", other)).clicked() {
                                    actions.push(Action::RestoreDefault);
                                    ui.close_menu();
                                }
                            } else if ui.button(t!("Définir comme gestionnaire de fichiers par défaut")).clicked() {
                                actions.push(Action::MakeDefault);
                                ui.close_menu();
                            }
                        }
                    });
                });
            });
        });
    }

    fn refresh_sidebar(&mut self) {
        if let Some(rx) = &self.side_rx {
            if let Ok(items) = rx.try_recv() {
                self.side_items = (Instant::now(), items);
                self.side_rx = None;
            }
            return;
        }
        if self.side_dirty || self.side_items.0.elapsed() > Duration::from_secs(5) {
            self.side_dirty = false;
            self.side_items.0 = Instant::now();
            let (tx, rx) = mpsc::channel();
            let (recent, net) = (self.gs.remember_recent, self.net_available);
            let sp: Vec<(String, PathBuf)> = self.sp_drives.iter().map(|d| (d.name.clone(), d.mount_point.clone())).collect();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                // Coffres ouverts, y compris par une autre fenêtre d'Arbora
                cryptomator::rescan();
                let _ = tx.send(side_items(recent, net, sp, cryptomator::unlocked()));
                ctx.request_repaint();
            });
            self.side_rx = Some(rx);
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        self.refresh_sidebar();
        let pal = self.palette;
        let body = body_size(ui);
        let current = self.current.clone();
        let icons = &self.icons;
        let items = &self.side_items.1;
        // Groupes d'étiquettes recalculés seulement quand les étiquettes changent
        let gen = tags::generation();
        if self.tag_side.0 != gen {
            let order: Vec<&str> = status_tags().iter().map(|(n, _)| *n).collect();
            self.tag_side = (gen, tags::sidebar_groups(&tags::visible_defs(), &order, &tags::collapsed_facets()));
        }
        let tag_groups = &self.tag_side.1;
        let dragged = self.dragging.as_ref();
        let mut target = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let mut last_group = 0u8;
            for item in items {
                if item.group != last_group {
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                    last_group = item.group;
                }
                let selected = current == item.path;
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), (body * 2.6).max(36.0)), ITEM_SENSE);
                let windows = pal.desktop == Desktop::Windows;
                if selected {
                    ui.painter().rect_filled(rect, pal.radius, pal.selection_bg());
                    if windows {
                        // Indicateur d'accent de Windows 11, à gauche de l'élément choisi
                        let pill = Rect::from_center_size(pos2(rect.left() + 2.5, rect.center().y), vec2(3.0, 16.0));
                        ui.painter().rect_filled(pill, 1.5, pal.accent);
                    }
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, pal.radius, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                let color = if selected { pal.selection_fg() } else { ui.visuals().text_color() };
                let icon_color = if windows { win_place_color(&item.icon).unwrap_or(color) } else { color };
                let ir = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(16.0, 16.0));
                icons.paint_symbolic(ui, ir, &item.icon, item.fallback, icon_color);
                ui.painter().with_clip_rect(rect).text(
                    pos2(rect.left() + 44.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    &item.label,
                    FontId::proportional(body),
                    color,
                );
                // Glisser des éléments sur un emplacement de la barre latérale
                if let Some(d) = dragged {
                    let over = ui.rect_contains_pointer(rect) && !d.contains(&item.path);
                    if over && !matches_virtual(&item.path) && item.path.is_dir() {
                        paint_drop(ui, rect);
                        target = Some(item.path.clone());
                    }
                }
                // Coffre ouvert : cadenas à droite pour le verrouiller (dessiné après
                // l'élément, il reçoit le clic en premier)
                let mut lock_clicked = false;
                if item.vault {
                    let lr = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), vec2(24.0, 24.0));
                    let lresp = ui.interact(lr, ui.id().with(("cm_verrou", &item.path)), Sense::click());
                    if lresp.hovered() {
                        ui.painter().rect_filled(lr, pal.radius, ui.visuals().widgets.active.weak_bg_fill);
                    }
                    icons.paint_symbolic(ui, Rect::from_center_size(lr.center(), vec2(16.0, 16.0)), "changes-prevent-symbolic", "🔒", color);
                    lock_clicked = lresp.on_hover_text(t!("Verrouiller le coffre")).clicked();
                    if lock_clicked {
                        actions.push(Action::CmLock(item.path.clone()));
                    }
                }
                let resp = resp.on_hover_text(item.path.display().to_string());
                if resp.clicked() && !lock_clicked {
                    actions.push(Action::Navigate(item.path.clone()));
                }
                if resp.middle_clicked() {
                    actions.push(Action::NewTab(item.path.clone()));
                }
                resp.context_menu(|ui| side_menu(ui, item, actions));
            }
            // Étiquettes : un clic affiche tout ce qui la porte ; déposer des éléments
            // dessus les étiquette
            if !tag_groups.is_empty() {
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(2.0);
                ui.label(RichText::new(t!("Étiquettes")).weak().size(body * 0.9));
                ui.add_space(2.0);
                // Entrée neutre : quitte la vue d'une étiquette et revient au dossier
                // d'avant. Grisée quand aucune étiquette n'est affichée.
                let in_tag = tags::is_tag_path(&current);
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), (body * 2.6).max(36.0)), Sense::click());
                if in_tag && resp.hovered() {
                    ui.painter().rect_filled(rect, pal.radius, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                let weak = ui.visuals().weak_text_color();
                ui.painter().circle_stroke(pos2(rect.left() + 20.0, rect.center().y), 5.5, egui::Stroke::new(1.2_f32, weak));
                ui.painter().line_segment(
                    [pos2(rect.left() + 16.0, rect.center().y + 4.0), pos2(rect.left() + 24.0, rect.center().y - 4.0)],
                    egui::Stroke::new(1.2_f32, weak),
                );
                let color = if in_tag { ui.visuals().text_color() } else { weak };
                ui.painter().with_clip_rect(rect).text(
                    pos2(rect.left() + 44.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    t!("Sans filtre"),
                    FontId::proportional(body),
                    color,
                );
                let resp = resp.on_hover_text(t!("Quitter la vue de l'étiquette et revenir au dossier"));
                if in_tag && resp.clicked() {
                    actions.push(Action::LeaveTagView);
                }
            }
            for g in tag_groups {
                // En-tête de facette : un clic replie ou déplie (retenu). Pendant un
                // glisser-déposer, tout est déplié pour pouvoir déposer sur une étiquette.
                let open = !g.collapsed || dragged.is_some();
                let indent = if g.facet.is_empty() { 0.0 } else { 12.0 };
                if !g.facet.is_empty() {
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), (body * 2.0).max(28.0)), Sense::click());
                    if resp.hovered() {
                        ui.painter().rect_filled(rect, pal.radius, ui.visuals().widgets.hovered.weak_bg_fill);
                    }
                    let weak = ui.visuals().weak_text_color();
                    paint_chevron(ui, pos2(rect.left() + 20.0, rect.center().y), open, weak);
                    ui.painter().with_clip_rect(rect).text(
                        pos2(rect.left() + 34.0, rect.center().y),
                        Align2::LEFT_CENTER,
                        &g.facet,
                        FontId::proportional(body * 0.95),
                        ui.visuals().text_color(),
                    );
                    ui.painter().text(
                        pos2(rect.right() - 10.0, rect.center().y),
                        Align2::RIGHT_CENTER,
                        g.tags.len().to_string(),
                        FontId::proportional(body * 0.85),
                        weak,
                    );
                    if resp.clicked() {
                        actions.push(Action::ToggleFacet(g.facet.clone()));
                    }
                }
                if !open {
                    continue;
                }
                for (full, short, color) in &g.tags {
                    let path = tags::tag_path(full);
                    let selected = current == path;
                    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), (body * 2.4).max(32.0)), ITEM_SENSE);
                    if selected {
                        ui.painter().rect_filled(rect, pal.radius, pal.selection_bg());
                    } else if resp.hovered() {
                        ui.painter().rect_filled(rect, pal.radius, ui.visuals().widgets.hovered.weak_bg_fill);
                    }
                    let text_color = if selected { pal.selection_fg() } else { ui.visuals().text_color() };
                    paint_tag_dot(ui, pos2(rect.left() + 20.0 + indent, rect.center().y), 6.0, *color);
                    ui.painter().with_clip_rect(rect).text(
                        pos2(rect.left() + 40.0 + indent, rect.center().y),
                        Align2::LEFT_CENTER,
                        short,
                        FontId::proportional(body),
                        text_color,
                    );
                    if dragged.is_some() && ui.rect_contains_pointer(rect) {
                        paint_drop(ui, rect);
                        target = Some(path.clone());
                    }
                    let resp = resp.on_hover_text(full.as_str());
                    if resp.clicked() {
                        actions.push(Action::Navigate(path.clone()));
                    }
                    if resp.middle_clicked() {
                        actions.push(Action::NewTab(path));
                    }
                    let def = tags::TagDef { name: full.clone(), color: *color };
                    resp.context_menu(|ui| tag_side_menu(ui, &def, actions));
                }
            }
        });
        if target.is_some() {
            self.drop_target = target;
        }
    }

    // -----------------------------------------------------------------------
    // Zone centrale
    // -----------------------------------------------------------------------

    /// Barre d'onglets (affichée à partir de deux onglets). Clic : changer d'onglet ;
    /// clic du milieu ou ✕ : fermer ; glisser : réordonner ; clic droit : menu ;
    /// + : nouvel onglet. Déposer des fichiers sur un onglet les y déplace.
    fn tab_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let pal = self.palette;
        let body = body_size(ui);
        let n = self.tabs.len();
        let h = 34.0;
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let plus_w = 34.0;
        let w = ((bar.width() - 8.0 - plus_w) / n as f32).clamp(60.0, 260.0);
        let tab_rect = |i: usize| Rect::from_min_size(pos2(bar.left() + 4.0 + i as f32 * w, bar.top() + 3.0), vec2(w - 4.0, h - 6.0));
        for i in 0..n {
            let path = if i == self.tab { self.current.clone() } else { self.tabs[i].current.clone() };
            let r = tab_rect(i);
            let tab_id = self.tabs[i].id;
            let resp = ui.interact(r, ui.id().with(("onglet", tab_id)), Sense::click_and_drag());
            let active = i == self.tab;
            let fill = if active {
                ui.visuals().widgets.active.weak_bg_fill
            } else if resp.hovered() {
                ui.visuals().widgets.hovered.weak_bg_fill
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(r, pal.radius, fill);
            let close = Rect::from_center_size(pos2(r.right() - 14.0, r.center().y), vec2(20.0, 20.0));
            let cresp = ui.interact(close, ui.id().with(("fermer_onglet", tab_id)), Sense::click());
            let text_rect = Rect::from_min_max(r.min + vec2(8.0, 0.0), pos2(close.left() - 4.0, r.max.y));
            let color = if active { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
            ui.painter().with_clip_rect(text_rect).text(
                text_rect.center(),
                Align2::CENTER_CENTER,
                short_middle(&tab_title(&path), 32),
                FontId::proportional(body),
                color,
            );
            // Croix de fermeture sur l'onglet actif ou survolé seulement (libadwaita)
            if active || resp.hovered() || cresp.hovered() {
                if cresp.hovered() {
                    ui.painter().rect_filled(close, 10.0, ui.visuals().widgets.hovered.bg_fill);
                }
                ui.painter().text(close.center(), Align2::CENTER_CENTER, "✕", FontId::proportional(body * 0.8), ui.visuals().weak_text_color());
            }
            let resp = resp.on_hover_text(path.display().to_string());
            if cresp.clicked() || resp.middle_clicked() {
                actions.push(Action::CloseTab(i));
            } else if resp.clicked() {
                actions.push(Action::SwitchTab(i));
            }
            // Glisser un onglet : il prend la place de celui qu'il survole
            if resp.dragged() {
                if let Some(p) = resp.interact_pointer_pos() {
                    let to = (((p.x - bar.left() - 4.0) / w).floor().max(0.0) as usize).min(n - 1);
                    if to != i {
                        actions.push(Action::MoveTab(i, to));
                    }
                }
            }
            resp.context_menu(|ui| {
                menu_style(ui);
                if mitem(ui, t!("Nouvel onglet"), t!("Ctrl+T"), true) {
                    actions.push(Action::NewTab(path.clone()));
                }
                if mitem(ui, t!("Dupliquer l'onglet"), "", true) {
                    actions.push(Action::NewTab(path.clone()));
                }
                msep(ui);
                if mitem(ui, t!("Fermer les autres onglets"), "", n > 1) {
                    actions.push(Action::CloseOtherTabs(i));
                }
                if mitem(ui, t!("Fermer l'onglet"), t!("Ctrl+W"), true) {
                    actions.push(Action::CloseTab(i));
                }
            });
            // Survol d'un onglet en glissant des fichiers : on y dépose
            if let Some(d) = &self.dragging {
                if ui.rect_contains_pointer(r) && !matches_virtual(&path) && !d.contains(&path) {
                    paint_drop(ui, r);
                    self.drop_target = Some(path.clone());
                }
            }
        }
        // Bouton + : nouvel onglet sur le dossier affiché
        let plus = Rect::from_min_size(pos2(tab_rect(n - 1).right() + 6.0, bar.top() + 5.0), vec2(plus_w - 10.0, h - 10.0));
        let presp = ui.interact(plus, ui.id().with("nouvel_onglet"), Sense::click()).on_hover_text(t!("Nouvel onglet (Ctrl+T)"));
        if presp.hovered() {
            ui.painter().rect_filled(plus, pal.radius, ui.visuals().widgets.hovered.weak_bg_fill);
        }
        ui.painter().text(plus.center(), Align2::CENTER_CENTER, "+", FontId::proportional(body * 1.3), ui.visuals().text_color());
        if presp.clicked() {
            actions.push(Action::NewTab(self.current.clone()));
        }
        let y = bar.bottom() - 0.5;
        ui.painter().hline(bar.x_range(), y, egui::Stroke::new(1.0_f32, pal.border));
    }

    fn central(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if self.tabs.len() > 1 {
            self.tab_bar(ui, actions);
        }
        let virt = self.is_virtual();
        let in_trash = self.in_trash();
        let can_paste = self.clipboard.is_some() && !in_trash && !virt;
        let no_create = in_trash || virt;
        if self.current == network_path() {
            self.network_bar(ui, actions);
        }

        if let Some(err) = &self.load_error {
            let color = ui.visuals().error_fg_color;
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(err.as_str()).color(color).size(15.0));
            });
            return;
        }

        let vis = self.visible();
        if vis.is_empty() && self.view != ViewMode::Columns {
            let msg = self.empty_message(in_trash);
            let resp = ui.allocate_response(ui.available_size(), Sense::click());
            ui.painter().text(
                resp.rect.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(17.0),
                ui.visuals().weak_text_color(),
            );
            let current = self.current.clone();
            let term = self.terminal.as_ref().map(|t| t.name.clone());
            resp.context_menu(|ui| background_menu(ui, &current, can_paste, no_create, term.as_deref(), actions));
            if self.dragging.is_some() && !no_create && resp.contains_pointer() {
                self.drop_target = Some(self.current.clone());
            }
            return;
        }

        match self.view {
            ViewMode::List => self.list_view(ui, &vis, can_paste, in_trash, no_create, actions),
            ViewMode::Grid => {
                if self.settings.sort_bar {
                    self.sort_bar(ui, actions);
                }
                self.wheel_zoom(ui, actions);
                self.grid_view(ui, &vis, can_paste, in_trash, no_create, actions)
            }
            ViewMode::Columns => {
                if self.settings.sort_bar {
                    self.sort_bar(ui, actions);
                }
                self.columns_view(ui, &vis, can_paste, in_trash, no_create, actions)
            }
        }
        self.scroll_to_selected = false;
    }

    /// Ctrl+molette ou pincement du pavé tactile sur la grille : un cran de taille
    /// d'icônes chaque fois que le geste a assez avancé (un cran par cran de molette)
    fn wheel_zoom(&mut self, ui: &egui::Ui, actions: &mut Vec<Action>) {
        if !ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
            self.zoom_acc = 1.0;
            return;
        }
        let z = ui.input(|i| i.zoom_delta());
        if z == 1.0 {
            return;
        }
        self.zoom_acc *= z;
        if self.zoom_acc > 1.15 {
            actions.push(Action::GridZoom(1));
            self.zoom_acc = 1.0;
        } else if self.zoom_acc < 1.0 / 1.15 {
            actions.push(Action::GridZoom(-1));
            self.zoom_acc = 1.0;
        }
    }

    /// Taille des icônes de la grille : celle choisie dans Arbora, sinon celle de
    /// GNOME (réglage « default-zoom-level » de Nautilus)
    fn grid_icon_px(&self) -> f32 {
        if self.settings.grid_icon > 0 {
            self.settings.grid_icon as f32
        } else {
            self.gs.grid_icon_size()
        }
    }

    fn set_grid_zoom(&mut self, px: f32) {
        self.settings.grid_icon = px as u32;
        // La sélection reste visible malgré le nouveau découpage en colonnes
        self.scroll_to_selected = true;
    }

    /// Message d'une vue vide : chargement, dossier vide, corbeille vide, aucun résultat…
    fn empty_message(&self, in_trash: bool) -> &'static str {
        if search::is_search_path(&self.current) {
            return match &self.search_run {
                Some(r) if !r.finished => t!("Recherche en cours…"),
                _ => t!("Aucun résultat"),
            };
        }
        if self.loading.is_some() {
            t!("Chargement…")
        } else if self.search.is_empty() {
            if self.current == recent_path() {
                t!("Aucun fichier récent")
            } else if self.current == starred_path() {
                t!("Aucun favori\nClic droit sur un fichier, puis « Ajouter aux favoris »")
            } else if tags::is_tag_path(&self.current) {
                t!("Aucun élément avec cette étiquette")
            } else if self.current == network_path() {
                if self.net_rx.is_some() {
                    t!("Recherche des ordinateurs du réseau…")
                } else {
                    t!("Aucun ordinateur trouvé sur le réseau")
                }
            } else if in_trash {
                t!("🗑  La corbeille est vide")
            } else {
                t!("📂  Dossier vide\nClic droit pour créer un fichier")
            }
        } else {
            t!("🔍  Aucun résultat")
        }
    }

    fn list_view(
        &mut self,
        ui: &mut egui::Ui,
        vis: &[usize],
        can_paste: bool,
        in_trash: bool,
        no_create: bool,
        actions: &mut Vec<Action>,
    ) {
        let favs = &self.favorites;
        let w = ui.available_width();
        let show_kind = w > 640.0;
        let body = body_size(ui);
        let icon_size = self.gs.list_icon_size();
        let row_h = (icon_size + 16.0).max(36.0);
        let round = self.palette.item_round();

        // En-têtes de colonnes cliquables pour trier
        let (hrect, _) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::hover());
        let c = Columns::new(hrect.left(), hrect.right(), show_kind);
        let name_x = hrect.left() + icon_size + 24.0;
        let mut heads = vec![(SortBy::Name, t!("Nom"), hrect.left(), c.name_end, name_x)];
        // Résultats de recherche : la colonne Type montre l'emplacement
        let in_search = search::is_search_path(&self.current);
        let loc_base: Option<(PathBuf, &str)> = in_search.then(|| {
            if self.search_scope() == search::Scope::Sub && self.search_origin.is_dir() {
                (self.search_origin.clone(), ".")
            } else {
                (dirs::home_dir().unwrap_or_default(), "~")
            }
        });
        if show_kind {
            let label = if in_search { t!("Emplacement") } else { t!("Type") };
            heads.push((SortBy::Kind, label, c.kind, c.size, c.kind));
        }
        heads.push((SortBy::Size, t!("Taille"), c.size, c.date, c.size));
        heads.push((SortBy::Modified, t!("Modifié"), c.date, hrect.right(), c.date));
        for (s, label, x0, x1, tx) in heads {
            let r = Rect::from_min_max(pos2(x0, hrect.top()), pos2(x1, hrect.bottom()));
            let resp = ui.interact(r, ui.id().with(("entete", label)), Sense::click());
            let text = sort_label_short(label, self.sort.position(s), self.sort.levels().len());
            let color = if resp.hovered() {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            ui.painter().text(pos2(tx, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(body * 0.9), color);
            let resp = resp.on_hover_text(t!("Clic : trier ; Maj+clic : ajouter comme critère suivant"));
            if resp.clicked() {
                let shift = ui.input(|i| i.modifiers.shift);
                actions.push(if shift { Action::SortAdd(s) } else { Action::SortBy(s) });
            }
        }

        let entries = &self.entries;
        let icons = &self.icons;
        let selected = self.selected.clone();
        let scroll = self.scroll_to_selected;
        // Éléments coupés (pâles, ciseaux) ou copiés (pastille de copie), sans recopie
        let cut_paths: &[PathBuf] = self.clipboard.as_ref().filter(|c| c.cut).map(|c| c.paths.as_slice()).unwrap_or(&[]);
        let copy_paths: &[PathBuf] = self.clipboard.as_ref().filter(|c| !c.cut).map(|c| c.paths.as_slice()).unwrap_or(&[]);
        let multi = &self.multi;
        let open_info = self.open_info.as_ref();
        let term_name = self.terminal.as_ref().map(|t| t.name.clone());
        let servers = &self.servers;
        let is_net = self.current == network_path();
        // Vue sans dossier propre (étiquette, recherche, Récents, Favoris) : « Ouvrir l'emplacement »
        let special_view = matches_virtual(&self.current) && !is_net;
        let sp_drives: &[sharepoint::Drive] = if is_net { &self.sp_drives } else { &[] };
        let multi_count = self.multi.len();
        let current = self.current.clone();
        let gs = &self.gs;
        let delete_now = gs.delete_permanently;

        let dragged = self.dragging.as_ref();
        let mut target: Option<PathBuf> = None;
        let auto_scroll = self.lasso.is_some() || dragged.is_some();
        let n = vis.len();
        let out = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .show(ui, |ui| {
                // Fond de la vue, enregistré avant les éléments : il reçoit les clics
                // et le lasso partout où il n'y a pas d'élément, y compris entre eux
                let clip = ui.clip_rect();
                let bg = ui.interact(clip, ui.id().with("fond_vue"), Sense::click_and_drag());
                // Vue virtualisée : la hauteur totale est réservée, mais seules les lignes
                // visibles sont créées et dessinées (rapide même avec 50 000 fichiers)
                let width = ui.available_width();
                let geom = Geom { origin: ui.cursor().min, step: vec2(0.0, row_h), cell: vec2(width, row_h), cols: 1, inset: Vec2::ZERO };
                ui.allocate_space(vec2(width, n as f32 * row_h + row_h));
                if scroll {
                    if let Some(k) = vis.iter().position(|&i| selected.as_ref() == Some(&entries[i].path)) {
                        ui.scroll_to_rect(geom.rect(k), None);
                    }
                }
                if auto_scroll {
                    edge_scroll(ui, clip);
                }
                for k in geom.range(clip, n) {
                    let e = &entries[vis[k]];
                    let rect = geom.rect(k);
                    let resp = ui.interact(rect, ui.id().with(&e.path), ITEM_SENSE);
                    let drop_here = is_drop_target(ui, rect, e, dragged);
                    if drop_here {
                        target = Some(e.path.clone());
                    }
                    let is_sel = multi.contains(&e.path) || selected.as_ref() == Some(&e.path);
                    let row = RowText {
                        icons,
                        date: fs_ops::format_time_gnome(e.modified, gs.clock_24h, gs.detailed_dates),
                        size: size_text(e, gs.item_counts),
                        location: loc_base.as_ref().map(|(base, mark)| location_of(&e.path, base, mark)),
                        icon: icons.file_uri(&e.path, e.kind),
                        icon_size,
                        body,
                    };
                    let is_cut = cut_paths.contains(&e.path);
                    let clip = if is_cut { Clipped::Cut } else if copy_paths.contains(&e.path) { Clipped::Copied } else { Clipped::No };
                    paint_row(ui, rect, e, is_sel, resp.hovered() || drop_here, show_kind, clip, &row, round);
                    if drop_here {
                        paint_drop(ui, rect.shrink2(Vec2::new(6.0, 1.0)));
                    }
                    item_clicks(&resp, e, gs.single_click, actions);
                    resp.context_menu(|ui| {
                        let info = MenuInfo {
                            in_trash,
                            delete_now,
                            starred: favs.contains(&e.path),
                            count: if multi.contains(&e.path) { multi_count } else { 1 },
                            open: open_info.filter(|(p, _)| *p == e.path).map(|(_, o)| o),
                            terminal: term_name.as_deref(),
                            saved_server: is_net && servers.iter().any(|s| s.uri() == e.path.to_string_lossy()),
                            sharepoint: sp_drives,
                            special: special_view,
                        };
                        item_menu(ui, e, &info, actions)
                    });
                }
                (bg, clip, geom)
            });
        let (bg, clip, geom) = out.inner;
        bg.context_menu(|ui| background_menu(ui, &current, can_paste, no_create, term_name.as_deref(), actions));
        self.background_input(ui, &bg, clip, geom, vis, target, actions);
    }

    fn grid_view(
        &mut self,
        ui: &mut egui::Ui,
        vis: &[usize],
        can_paste: bool,
        in_trash: bool,
        no_create: bool,
        actions: &mut Vec<Action>,
    ) {
        let favs = &self.favorites;
        let body = body_size(ui);
        let icon_px = self.grid_icon_px();
        // Case un peu plus large que l'icône pour le nom ; les grandes icônes n'ont pas
        // besoin d'autant de marge
        let tile = vec2((icon_px * 1.75 + 16.0).min(icon_px + 96.0).max(112.0), icon_px + 16.0 + body * 1.3 * 3.0 + 10.0);
        let spacing = 6.0;
        let entries = &self.entries;
        let icons = &self.icons;
        let thumbs = &mut self.thumbs;
        let selected = self.selected.clone();
        let scroll = self.scroll_to_selected;
        // Éléments coupés (pâles, ciseaux) ou copiés (pastille de copie), sans recopie
        let cut_paths: &[PathBuf] = self.clipboard.as_ref().filter(|c| c.cut).map(|c| c.paths.as_slice()).unwrap_or(&[]);
        let copy_paths: &[PathBuf] = self.clipboard.as_ref().filter(|c| !c.cut).map(|c| c.paths.as_slice()).unwrap_or(&[]);
        let multi = &self.multi;
        let open_info = self.open_info.as_ref();
        let term_name = self.terminal.as_ref().map(|t| t.name.clone());
        let servers = &self.servers;
        let is_net = self.current == network_path();
        // Vue sans dossier propre (étiquette, recherche, Récents, Favoris) : « Ouvrir l'emplacement »
        let special_view = matches_virtual(&self.current) && !is_net;
        let sp_drives: &[sharepoint::Drive] = if is_net { &self.sp_drives } else { &[] };
        let multi_count = self.multi.len();
        let current = self.current.clone();
        let single = self.gs.single_click;
        let delete_now = self.gs.delete_permanently;
        let round = self.palette.item_round();
        let sel_fg = ui.visuals().selection.stroke.color;
        let text_fg = ui.visuals().text_color();
        let mut cols = 1usize;

        let dragged = self.dragging.as_ref();
        let mut target: Option<PathBuf> = None;
        let auto_scroll = self.lasso.is_some() || dragged.is_some();
        let n = vis.len();
        let out = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .show(ui, |ui| {
                let clip = ui.clip_rect();
                let bg = ui.interact(clip, ui.id().with("fond_vue"), Sense::click_and_drag());
                let w = ui.available_width() - 16.0;
                cols = (((w + spacing) / (tile.x + spacing)).floor() as usize).max(1);
                // Répartit l'espace restant pour centrer la grille, comme Nautilus
                let extra = (w - cols as f32 * (tile.x + spacing)).max(0.0) / cols as f32;
                let tile = vec2(tile.x + extra, tile.y);
                let rows = (n + cols - 1) / cols;
                let geom = Geom {
                    origin: ui.cursor().min + vec2(8.0, 8.0),
                    step: tile + Vec2::splat(spacing),
                    cell: tile,
                    cols,
                    // Le lasso ne touche que la partie centrale de la case (icône et nom)
                    inset: vec2(((tile.x - icon_px) / 2.0 - 8.0).max(0.0), 0.0),
                };
                ui.allocate_space(vec2(w + 16.0, 8.0 + rows as f32 * (tile.y + spacing) + tile.y * 0.5));
                if scroll {
                    if let Some(k) = vis.iter().position(|&i| selected.as_ref() == Some(&entries[i].path)) {
                        ui.scroll_to_rect(geom.rect(k), None);
                    }
                }
                if auto_scroll {
                    edge_scroll(ui, clip);
                }
                // Seules les rangées visibles sont créées et dessinées
                for k in geom.range(clip, n) {
                    let e = &entries[vis[k]];
                    let is_sel = multi.contains(&e.path) || selected.as_ref() == Some(&e.path);
                    let clip_state = if cut_paths.contains(&e.path) {
                        Clipped::Cut
                    } else if copy_paths.contains(&e.path) {
                        Clipped::Copied
                    } else {
                        Clipped::No
                    };
                    let base = if is_sel { sel_fg } else { text_fg };
                    let color = item_color(base, clip_state, e.hidden && !is_sel);
                    // Seuls l'icône et le nom réagissent : entre eux, c'est le fond de la vue
                    let lay = tile_layout(ui, geom.rect(k), &e.name, icon_px, body, color);
                    let resp = ui.interact(lay.hit, ui.id().with(&e.path), ITEM_SENSE);
                    let drop_here = is_drop_target(ui, lay.hit, e, dragged);
                    if drop_here {
                        target = Some(e.path.clone());
                    }
                    let icon = icons.file_uri(&e.path, e.kind);
                    let thumb = if e.is_dir { None } else { thumbs.get(&e.path, fs_ops::mtime_secs(e.modified), e.kind) };
                    paint_tile(icons, ui, &lay, e, is_sel, resp.hovered() || drop_here, clip_state, icon, thumb, round);
                    if drop_here {
                        paint_drop(ui, lay.hit);
                    }
                    item_clicks(&resp, e, single, actions);
                    let resp = resp.on_hover_text(e.name.as_str());
                    resp.context_menu(|ui| {
                        let info = MenuInfo {
                            in_trash,
                            delete_now,
                            starred: favs.contains(&e.path),
                            count: if multi.contains(&e.path) { multi_count } else { 1 },
                            open: open_info.filter(|(p, _)| *p == e.path).map(|(_, o)| o),
                            terminal: term_name.as_deref(),
                            saved_server: is_net && servers.iter().any(|s| s.uri() == e.path.to_string_lossy()),
                            sharepoint: sp_drives,
                            special: special_view,
                        };
                        item_menu(ui, e, &info, actions)
                    });
                }
                (bg, clip, geom)
            });
        self.grid_cols = cols;
        let (bg, clip, geom) = out.inner;
        bg.context_menu(|ui| background_menu(ui, &current, can_paste, no_create, term_name.as_deref(), actions));
        self.background_input(ui, &bg, clip, geom, vis, target, actions);
    }

    /// Fond de la vue : clic = tout désélectionner, glisser = lasso. Mémorise aussi
    /// le dossier survolé pendant un glisser-déposer.
    #[allow(clippy::too_many_arguments)]
    /// Vue en colonnes, comme le Finder : une colonne par dossier, de la première
    /// colonne (`col_root`) jusqu'au dossier affiché. Les colonnes de gauche viennent
    /// d'un cache rempli en arrière-plan : la fenêtre n'attend jamais une lecture. La
    /// dernière colonne est le dossier affiché, avec recherche, sélection multiple et
    /// glisser-déposer. Chaque colonne est virtualisée comme la liste.
    fn columns_view(
        &mut self,
        ui: &mut egui::Ui,
        vis: &[usize],
        can_paste: bool,
        in_trash: bool,
        no_create: bool,
        actions: &mut Vec<Action>,
    ) {
        let dirs = column_dirs(&self.col_root, &self.current);
        let last = dirs.len() - 1;
        // Colonnes de gauche à lire (absentes, ou à relire après un chargement)
        for d in &dirs[..last] {
            if self.col_fresh.insert(d.clone()) {
                let (tx, dir, hidden, ctx) = (self.col_tx.clone(), d.clone(), self.show_hidden, self.ctx.clone());
                std::thread::spawn(move || {
                    let v = fs_ops::read_dir(&dir, hidden).unwrap_or_default();
                    let _ = tx.send((dir, v));
                    ctx.request_repaint();
                });
            }
        }
        // Seules les colonnes affichées restent en mémoire
        self.col_cache.retain(|k, _| dirs[..last].contains(k));
        let grew = dirs.len() != self.col_count;
        self.col_count = dirs.len();

        let body = body_size(ui);
        let icon_size = 20.0;
        let row_h = (body * 2.2).max(28.0);
        let col_w = (body * 19.0).clamp(210.0, 320.0);
        let round = self.palette.item_round();
        let favs = &self.favorites;
        let entries = &self.entries;
        let cache = &self.col_cache;
        let icons = &self.icons;
        let gs = &self.gs;
        let selected = self.selected.clone();
        let scroll = self.scroll_to_selected;
        let cut_paths: &[PathBuf] = self.clipboard.as_ref().filter(|c| c.cut).map(|c| c.paths.as_slice()).unwrap_or(&[]);
        let copy_paths: &[PathBuf] = self.clipboard.as_ref().filter(|c| !c.cut).map(|c| c.paths.as_slice()).unwrap_or(&[]);
        let multi = &self.multi;
        let multi_count = self.multi.len();
        let open_info = self.open_info.as_ref();
        let term_name = self.terminal.as_ref().map(|t| t.name.clone());
        let servers = &self.servers;
        let is_net = self.current == network_path();
        // Vue sans dossier propre (étiquette, recherche, Récents, Favoris) : « Ouvrir l'emplacement »
        let special_view = matches_virtual(&self.current) && !is_net;
        let sp_drives: &[sharepoint::Drive] = if is_net { &self.sp_drives } else { &[] };
        let current = self.current.clone();
        let empty_msg = self.empty_message(in_trash);
        let dragged = self.dragging.as_ref();
        let mut target: Option<PathBuf> = None;
        let mut over_col: Option<usize> = None;
        let sep = ui.visuals().widgets.noninteractive.bg_stroke;

        egui::ScrollArea::horizontal()
            .id_salt("vue_colonnes")
            .auto_shrink([false, false])
            .drag_to_scroll(false)
            .show(ui, |ui| {
                let h = ui.available_height();
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (ci, dir) in dirs.iter().enumerate() {
                        let is_last = ci == last;
                        // Élément de cette colonne qui mène à la suivante (surligné)
                        let on_path = dirs.get(ci + 1);
                        let list: &[Entry] = if is_last { entries } else { cache.get(dir).map(Vec::as_slice).unwrap_or(&[]) };
                        let count = if is_last { vis.len() } else { list.len() };
                        let at = |k: usize| if is_last { &list[vis[k]] } else { &list[k] };
                        let col = ui.allocate_ui_with_layout(vec2(col_w, h), Layout::top_down(Align::Min), |ui| {
                            ui.set_min_size(vec2(col_w, h));
                            egui::ScrollArea::vertical()
                                .id_salt(("colonne", dir))
                                .auto_shrink([false, false])
                                .drag_to_scroll(false)
                                .show(ui, |ui| {
                                    let clip = ui.clip_rect();
                                    let bg = ui.interact(clip, ui.id().with(("fond_colonne", ci)), Sense::click());
                                    let width = ui.available_width();
                                    let geom = Geom { origin: ui.cursor().min, step: vec2(0.0, row_h), cell: vec2(width, row_h), cols: 1, inset: Vec2::ZERO };
                                    ui.allocate_space(vec2(width, count as f32 * row_h + 4.0));
                                    // Élément à montrer : la sélection (dernière colonne) ou
                                    // le dossier ouvert (colonnes de gauche)
                                    let show = if is_last { scroll.then(|| selected.as_ref()).flatten() } else { grew.then_some(on_path).flatten() };
                                    if let Some(p) = show {
                                        if let Some(k) = (0..count).find(|&k| &at(k).path == p) {
                                            ui.scroll_to_rect(geom.rect(k), None);
                                        }
                                    }
                                    if dragged.is_some() {
                                        edge_scroll(ui, clip);
                                        if bg.contains_pointer() {
                                            over_col = Some(ci);
                                        }
                                    }
                                    for k in geom.range(clip, count) {
                                        let e = at(k);
                                        let rect = geom.rect(k);
                                        let resp = ui.interact(rect, ui.id().with(&e.path), ITEM_SENSE);
                                        let drop_here = is_drop_target(ui, rect, e, dragged);
                                        if drop_here {
                                            target = Some(e.path.clone());
                                        }
                                        let mark = if is_last && (multi.contains(&e.path) || selected.as_ref() == Some(&e.path)) {
                                            ColMark::Selected
                                        } else if on_path == Some(&e.path) {
                                            ColMark::Path
                                        } else {
                                            ColMark::None
                                        };
                                        let clipped = if cut_paths.contains(&e.path) {
                                            Clipped::Cut
                                        } else if copy_paths.contains(&e.path) {
                                            Clipped::Copied
                                        } else {
                                            Clipped::No
                                        };
                                        let uri = icons.file_uri(&e.path, e.kind);
                                        let look = ColRow { icons, icon: uri.as_deref(), icon_size, body, round };
                                        paint_col_row(ui, rect, e, mark, resp.hovered() || drop_here, clipped, &look);
                                        if drop_here {
                                            paint_drop(ui, rect.shrink2(Vec2::new(4.0, 1.0)));
                                        }
                                        column_clicks(&resp, e, dir, is_last, gs.single_click, actions);
                                        resp.context_menu(|ui| {
                                            let info = MenuInfo {
                                                in_trash,
                                                delete_now: gs.delete_permanently,
                                                starred: favs.contains(&e.path),
                                                count: if is_last && multi.contains(&e.path) { multi_count } else { 1 },
                                                open: open_info.filter(|(p, _)| *p == e.path).map(|(_, o)| o),
                                                terminal: term_name.as_deref(),
                                                saved_server: is_net && servers.iter().any(|s| s.uri() == e.path.to_string_lossy()),
                            sharepoint: sp_drives,
                            special: special_view,
                                            };
                                            item_menu(ui, e, &info, actions)
                                        });
                                    }
                                    if is_last && count == 0 {
                                        ui.painter().text(
                                            clip.center(),
                                            Align2::CENTER_CENTER,
                                            empty_msg,
                                            FontId::proportional(body * 1.1),
                                            ui.visuals().weak_text_color(),
                                        );
                                    }
                                    // Clic dans le vide : désélection dans la dernière colonne,
                                    // retour à cette colonne ailleurs
                                    if bg.clicked() {
                                        actions.push(if is_last { Action::Deselect } else { Action::Navigate(dir.clone()) });
                                    }
                                    if is_last {
                                        bg.context_menu(|ui| background_menu(ui, &current, can_paste, no_create, term_name.as_deref(), actions));
                                    }
                                });
                        });
                        let r = col.response.rect;
                        ui.painter().vline(r.right() - 0.5, r.y_range(), sep);
                        if is_last && grew {
                            ui.scroll_to_rect(r, Some(Align::Max));
                        }
                    }
                });
            });

        if self.dragging.is_some() {
            if target.is_some() {
                self.drop_target = target;
            } else if let Some(ci) = over_col {
                if !self.is_virtual() && !(ci == last && no_create) {
                    self.drop_target = Some(dirs[ci].clone());
                }
            }
        }
    }

    fn background_input(
        &mut self,
        ui: &egui::Ui,
        bg: &egui::Response,
        clip: Rect,
        geom: Geom,
        vis: &[usize],
        target: Option<PathBuf>,
        actions: &mut Vec<Action>,
    ) {
        if self.dragging.is_some() {
            if target.is_some() {
                self.drop_target = target;
            } else if bg.contains_pointer() && !self.is_virtual() {
                // Déposé dans le vide : dans le dossier affiché
                self.drop_target = Some(self.current.clone());
            }
        }
        if bg.clicked() {
            actions.push(Action::Deselect);
        }
        let add = ui.input(|i| i.modifiers.command || i.modifiers.shift);
        if bg.drag_started_by(egui::PointerButton::Primary) {
            if let Some(o) = ui.input(|i| i.pointer.press_origin()) {
                let base = if add { self.multi.clone() } else { HashSet::new() };
                // Point de départ mémorisé par rapport au contenu : il suit le défilement
                self.lasso = Some((o - geom.origin, base));
            }
        }
        if let Some((start, base)) = &self.lasso {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                let r = Rect::from_two_pos(geom.origin + *start, pos);
                let mut sel: Vec<PathBuf> = base.iter().cloned().collect();
                // Seules les rangées touchées par le rectangle sont examinées
                for k in geom.range(r, vis.len()) {
                    let p = &self.entries[vis[k]].path;
                    if geom.rect(k).shrink2(geom.inset).intersects(r) && !base.contains(p) {
                        sel.push(p.clone());
                    }
                }
                let changed = sel.len() != self.multi.len() || sel.iter().any(|p| !self.multi.contains(p));
                if changed {
                    if sel.is_empty() {
                        actions.push(Action::Deselect);
                    } else {
                        actions.push(Action::SetSelection(sel));
                    }
                }
                let v = ui.visuals();
                let painter = ui.painter().with_clip_rect(clip);
                let r = r.intersect(clip);
                painter.rect_filled(r, 2.0, v.selection.bg_fill.gamma_multiply(0.25));
                painter.rect_stroke(r, 2.0, egui::Stroke::new(1.0_f32, v.selection.bg_fill));
            }
            if bg.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                self.lasso = None;
            }
        }
    }

    // -----------------------------------------------------------------------
    // Aperçu
    // -----------------------------------------------------------------------

    fn preview_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        // L'aperçu prend toute la hauteur, moins environ 110 points pour le nom, une
        // ligne d'informations, « Détails » et les boutons. Une page de plusieurs
        // pages perd encore la ligne de navigation.
        let body = ui.text_style_height(&egui::TextStyle::Body);
        let multi = matches!(self.preview.as_ref().map(|p| &p.content), Some(preview::Content::Pdf { pages, .. }) if *pages > 1);
        let reserve = body * 5.5 + 24.0 + if multi { body + 12.0 } else { 0.0 };
        preview::set_panel_height(ui.ctx(), (ui.available_height() - reserve).max(220.0));
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                if let Some(p) = &self.preview {
                    if let Some(n) = preview::show(ui, &self.icons, p, false) {
                        actions.push(Action::PdfPage(n));
                    }
                    if self.selected.is_some() {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.small_button(t!("Ouvrir")).clicked() {
                                actions.push(Action::Open(p.path.clone()));
                            }
                            if !p.is_dir && ui.small_button(t!("Aperçu rapide")).on_hover_text(t!("Espace")).clicked() {
                                actions.push(Action::QuickLook);
                            }
                        });
                    }
                }
            });
    }

    fn quicklook_window(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !self.quicklook {
            return;
        }
        let Some(p) = &self.preview else {
            self.quicklook = false;
            return;
        };
        let mut open = true;
        let screen = ctx.screen_rect();
        let open_label = match self.open_info.as_ref().filter(|(t, _)| *t == p.path).and_then(|(_, o)| o.default.as_ref()) {
            Some(app) => tf!("Ouvrir avec {}", app.name),
            None => t!("Ouvrir").to_string(),
        };
        // Grande fenêtre, comme l'aperçu de GNOME (Sushi) : l'image est montrée à sa
        // taille réelle tant qu'elle tient
        let size = [(screen.width() * 0.7).clamp(480.0, 1200.0), (screen.height() * 0.85).max(360.0)];
        egui::Window::new(p.name.as_str())
            .id(egui::Id::new("apercu_rapide"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(size)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(screen.center())
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height(screen.height() - 140.0)
                    .show(ui, |ui| {
                        if let Some(n) = preview::show(ui, &self.icons, p, true) {
                            actions.push(Action::PdfPage(n));
                        }
                    });
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .button(open_label.as_str())
                        .on_hover_text(t!("Espace ou Échap pour fermer, ↑ ↓ pour parcourir, Page ↑ ↓ pour les pages ou les feuilles"))
                        .clicked()
                    {
                        actions.push(Action::OpenExternal(p.path.clone()));
                    }
                });
            });
        if !open {
            self.quicklook = false;
        }
    }

    // -----------------------------------------------------------------------
    // Dialogues
    // -----------------------------------------------------------------------

    fn new_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.new_dialog.take() else {
            return;
        };
        let mut open = true;
        let mut submit = false;
        let mut cancel = false;

        egui::Window::new(t!("Créer un nouvel élément"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.label(RichText::new(t!("Type")).weak());
                let prev = d.kind;
                egui::Grid::new("types_nouveaux").num_columns(2).spacing([6.0, 4.0]).show(ui, |ui| {
                    for (i, k) in NewKind::ALL.iter().enumerate() {
                        ui.selectable_value(&mut d.kind, *k, format!("{}  {}", k.icon(), k.label()));
                        if i % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
                if d.kind != prev && d.name == prev.default_name() {
                    d.name = d.kind.default_name().to_string();
                }

                ui.add_space(8.0);
                ui.label(RichText::new(t!("Nom")).weak());
                ui.horizontal(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(360.0));
                    if d.focus {
                        r.request_focus();
                        d.focus = false;
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit = true;
                    }
                    let ext = d.kind.extension();
                    if !ext.is_empty() {
                        ui.label(RichText::new(format!(".{ext}")).weak());
                    }
                });

                if d.kind.accepts_content() {
                    ui.add_space(8.0);
                    ui.label(RichText::new(t!("Contenu de départ (facultatif)")).weak());
                    ui.add(
                        egui::TextEdit::multiline(&mut d.content)
                            .desired_rows(6)
                            .desired_width(f32::INFINITY)
                            .hint_text(d.kind.content_hint()),
                    );
                }

                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(t!("  Créer  ")).clicked() {
                        submit = true;
                    }
                    if ui.button(t!("Annuler")).clicked() {
                        cancel = true;
                    }
                });
            });

        if submit {
            match create::create(&self.current, &d.name, d.kind, &d.content) {
                Ok(p) => {
                    self.push_undo(ops::Undo::Created(p.clone()));
                    self.reload();
                    self.select_if_present(p.clone());
                    self.info(tf!("« {} » créé", name_of(&p)));
                }
                Err(e) => {
                    self.error(e.to_string());
                    self.new_dialog = Some(d);
                }
            }
        } else if open && !cancel {
            self.new_dialog = Some(d);
        }
    }

    fn rename_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.rename.take() else {
            return;
        };
        let heading = if d.path.is_dir() { t!("Renommer le dossier") } else { t!("Renommer le fichier") };
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "renommer",
                heading,
                body: "",
                buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Renommer"), dialog::Look::Suggested)],
                cancel: 0,
                default: Some(1),
            },
            |ui| {
                dialog::entry(ui, &mut d.name, &mut d.focus, t!("Nouveau nom"));
            },
        );
        let (submit, cancel, open) = (answer == Some(1), answer == Some(0), true);

        if submit {
            let new_name = d.name.trim().to_string();
            if new_name.is_empty() || new_name.contains('/') {
                self.error(t!("Nom invalide"));
                self.rename = Some(d);
                return;
            }
            let target = d.path.with_file_name(&new_name);
            if target == d.path {
                return;
            }
            if target.exists() {
                self.error(tf!("« {} » existe déjà", new_name));
                self.rename = Some(d);
                return;
            }
            match fs::rename(&d.path, &target) {
                Ok(()) => {
                    if favorites::moved(&mut self.favorites, &d.path, &target) {
                        let _ = favorites::save(&self.favorites);
                    }
                    tags::moved(&d.path, &target);
                    self.push_undo(ops::Undo::Rename(d.path.clone(), target.clone()));
                    self.selected = None;
                    self.reload();
                    self.select_if_present(target);
                    self.info(t!("Élément renommé"));
                }
                Err(e) => {
                    self.error(tf!("Impossible de renommer : {}", e));
                    self.rename = Some(d);
                }
            }
        } else if open && !cancel {
            self.rename = Some(d);
        }
    }

    /// Boîte « Remplacer « x » ? » pour le premier conflit non réglé
    fn conflicts_ui(&mut self, ctx: &egui::Context) {
        let Some(mut c) = self.conflicts.take() else {
            return;
        };
        let Some(i) = c.items.iter().position(|(_, d)| d.is_none()) else {
            // Tout est réglé : l'opération démarre
            let items = c.items.into_iter().filter_map(|(s, d)| Some((s, d?))).collect();
            self.start_replacing(c.kind, items, c.replace, c.undo);
            return;
        };
        let src = c.items[i].0.clone();
        let name = name_of(&src);
        let existing = c.dir.join(&name);
        if c.name_for != Some(i) {
            c.name = name_of(&ops::free_path(&c.dir, &name, &planned(&c.items)));
            c.name_for = Some(i);
            c.focus = false;
        }
        let left = c.items.iter().filter(|(_, d)| d.is_none()).count();
        if c.info.as_ref().map(|x| x.0) != Some(i) {
            let describe = |p: &Path| -> String {
                match fs::metadata(p) {
                    Ok(m) if m.is_dir() => match fs_ops::count_children(p, true) {
                        Some(n) => tf!("Dossier, {} éléments, modifié le {}", n, fs_ops::format_time(m.modified().ok())),
                        None => tf!("Dossier, modifié le {}", fs_ops::format_time(m.modified().ok())),
                    },
                    Ok(m) => tf!("{}, modifié le {}", fs_ops::human_size(m.len()), fs_ops::format_time(m.modified().ok())),
                    Err(_) => String::new(),
                }
            };
            let existing_dir = existing.is_dir();
            c.info = Some((i, src.is_dir() && existing_dir, existing_dir, describe(&existing), describe(&src)));
        }
        let (merge, existing_dir, old_info, new_info) = match &c.info {
            Some((_, m, e, o, n)) => (*m, *e, o.clone(), n.clone()),
            None => (false, false, String::new(), String::new()),
        };
        let short = short_middle(&name, 40);
        let heading = if merge { tf!("Fusionner le dossier « {} » ?", short) } else { tf!("Remplacer « {} » ?", short) };
        let where_ = name_of(&c.dir);
        let body = if merge {
            tf!("Un dossier du même nom existe déjà dans « {} ». Les éléments copiés y sont ajoutés, les fichiers du même nom sont remplacés.", where_)
        } else if existing_dir {
            tf!("Un dossier du même nom existe déjà dans « {} ». Le remplacer le met à la corbeille.", where_)
        } else {
            tf!("Un fichier du même nom existe déjà dans « {} ». Le remplacer le met à la corbeille.", where_)
        };
        let replace_label = if merge { t!("Fusionner") } else { t!("Remplacer") };
        let replace_look = if merge { dialog::Look::Suggested } else { dialog::Look::Destructive };
        let mut all = c.all;
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "conflit",
                heading: &heading,
                body: &body,
                buttons: &[
                    (t!("Annuler"), dialog::Look::Normal),
                    (t!("Ignorer"), dialog::Look::Normal),
                    (t!("Garder les deux"), dialog::Look::Normal),
                    (replace_label, replace_look),
                ],
                cancel: 0,
                default: Some(2),
            },
            |ui| {
                ui.label(RichText::new(tf!("Existant : {}", old_info)).weak());
                ui.label(RichText::new(tf!("Nouveau : {}", new_info)).weak());
                ui.add_space(6.0);
                ui.label(t!("Nom de la copie, si vous gardez les deux :"));
                dialog::entry(ui, &mut c.name, &mut c.focus, t!("Nouveau nom"));
                if left > 1 {
                    ui.checkbox(&mut all, tf!("Appliquer aux {} conflits", left));
                }
                ui.add_space(4.0);
            },
        );
        c.all = all;
        let choice = match answer {
            Some(0) => {
                self.info(t!("Opération annulée"));
                return;
            }
            Some(1) => Resolve::Skip,
            Some(2) => Resolve::KeepBoth,
            Some(3) => Resolve::Replace,
            _ => {
                self.conflicts = Some(c);
                return;
            }
        };
        // Nom choisi pour « Garder les deux » (conflit affiché seulement)
        if choice == Resolve::KeepBoth {
            let n = c.name.trim().to_string();
            let target = c.dir.join(&n);
            if n.is_empty() || n.contains('/') || n.contains('\\') {
                self.error(t!("Nom invalide"));
                self.conflicts = Some(c);
                return;
            }
            if fs::symlink_metadata(&target).is_ok() || planned(&c.items).contains(&target) {
                self.error(tf!("« {} » existe déjà", n));
                self.conflicts = Some(c);
                return;
            }
            c.items[i].1 = Some(target);
        } else {
            resolve(&mut c, i, choice);
        }
        if c.all {
            while let Some(j) = c.items.iter().position(|(_, d)| d.is_none()) {
                resolve(&mut c, j, choice);
            }
        }
        self.conflicts = Some(c);
        ctx.request_repaint();
    }

    fn confirm_ui(&mut self, ctx: &egui::Context) {
        let Some(paths) = self.confirm_delete.clone() else {
            return;
        };
        let heading = if paths.len() == 1 {
            tf!("Supprimer définitivement « {} » ?", short_middle(&name_of(&paths[0]), 40))
        } else {
            tf!("Supprimer définitivement {} éléments ?", paths.len())
        };
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "supprimer",
                heading: &heading,
                body: t!("Les éléments supprimés ne passent pas par la corbeille et ne peuvent pas être récupérés."),
                buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Supprimer"), dialog::Look::Destructive)],
                cancel: 0,
                default: None,
            },
            |_| {},
        );
        let (confirm, cancel, open) = (answer == Some(1), answer == Some(0), true);
        if confirm {
            self.confirm_delete = None;
            let mut done = 0;
            for p in &paths {
                match fs_ops::delete_permanently(p) {
                    Ok(()) => done += 1,
                    Err(e) => self.error(tf!("Impossible de supprimer « {} » : {}", name_of(p), e)),
                }
            }
            if done > 0 {
                self.selected = None;
                self.multi.clear();
                self.reload();
                self.info(if done == 1 { t!("Élément supprimé").to_string() } else { tf!("{} éléments supprimés", done) });
            }
        } else if !open || cancel {
            self.confirm_delete = None;
        }
    }

    // -----------------------------------------------------------------------
    // Barre d'état
    // -----------------------------------------------------------------------

}

/// À la fermeture : arrêter le processus qui suit les réglages de GNOME
impl Drop for FileManager {
    fn drop(&mut self) {
        theme::stop_watchers();
        // Aucun coffre ne reste ouvert après Arbora
        cryptomator::lock_all();
        // Dernier dossier ouvert, pour la préférence « Au démarrage : dernier dossier »
        if !self.is_virtual() && self.current.is_dir() {
            self.settings.last_folder = Some(self.current.clone());
        }
        // Onglets ouverts, rouverts au prochain démarrage si « dernier dossier » est choisi
        if !self.tabs.is_empty() {
            let cur = self.snapshot();
            self.tabs[self.tab] = cur;
            self.settings.tabs = self.tabs.iter().map(|t| t.current.clone()).filter(|p| p.is_dir()).collect();
        }
        self.save_settings();
    }
}

/// Champs utilisateur, domaine (SMB) et mot de passe des fenêtres de connexion
fn credential_fields(ui: &mut egui::Ui, user: &mut String, domain: Option<&mut String>, password: &mut String, focus: &mut bool) {
    egui::Grid::new(ui.id().with("identifiants")).num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
        ui.label(t!("Utilisateur"));
        let r = ui.add(egui::TextEdit::singleline(user).desired_width(220.0));
        if *focus {
            r.request_focus();
            *focus = false;
        }
        ui.end_row();
        if let Some(d) = domain {
            ui.label(t!("Domaine"));
            ui.add(egui::TextEdit::singleline(d).hint_text("WORKGROUP").desired_width(220.0));
            ui.end_row();
        }
        ui.label(t!("Mot de passe"));
        ui.add(egui::TextEdit::singleline(password).password(true).desired_width(220.0));
        ui.end_row();
    });
}

/// Liste des serveurs enregistrés, à côté des préférences
fn servers_path() -> PathBuf {
    settings_path().with_file_name("serveurs")
}

/// ~/.config/arbora/preferences (Linux), %APPDATA%\arbora\preferences (Windows)
pub fn settings_path() -> PathBuf {
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join(desktop::APP_DIR).join("preferences")
}

impl eframe::App for FileManager {
    /// Fond transparent : les coins arrondis sont peints par l'application
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        if self.csd {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            visuals.panel_fill.to_normalized_gamma_f32()
        }
    }

    /// Molette de la souris : egui avance de 40 points par cran, deux fois moins que
    /// GTK ou l'Explorateur Windows. On double ces pas (le pavé tactile, qui envoie des
    /// déplacements en points, n'est pas touché).
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        for e in &mut raw_input.events {
            if let egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta, .. } = e {
                *delta *= self.settings.scroll_speed;
            }
        }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let frame_start = Instant::now();
        // Réglages du système reçus du fil de surveillance
        let mut changed = false;
        if let Some(rx) = &self.prefs_rx {
            while let Ok(p) = rx.try_recv() {
                self.prefs = p;
                changed = true;
            }
        }
        if changed {
            let dark = self.prefs.dark.unwrap_or(self.palette.dark);
            let accent = self.prefs.accent.unwrap_or(theme::default_accent(self.desktop));
            self.palette = Palette::new(self.desktop, dark, accent, self.prefs.kde.as_ref());
            let name = self
                .prefs
                .icon_theme
                .clone()
                .unwrap_or_else(|| default_icon_theme(self.desktop).to_string());
            self.icons.load_theme(&name, ctx);
            self.apply_gnome(ctx);
        }
        if !self.gs_applied && self.desktop != Desktop::Gnome {
            // KDE, Windows, macOS : les réglages viennent du fichier de préférences
            let g = self.local_gs();
            self.apply_gs(ctx, g);
        }
        self.icons.poll();
        self.thumbs.poll(ctx);
        self.poll_network();
        self.poll_background();
        self.search_tick(ctx);
        self.poll_jobs();
        if self.dragging.is_some() {
            self.drop_target = None;
        }

        // « Afficher dans le dossier » demandé par une autre application
        let mut cmds = Vec::new();
        if let Some(rx) = &self.fm_rx {
            while let Ok(c) = rx.try_recv() {
                cmds.push(c);
            }
        }
        for c in cmds {
            match c {
                FmCmd::ShowFolder(p) => self.navigate(p),
                FmCmd::ShowItem(p) => {
                    if let Some(parent) = p.parent() {
                        self.navigate(parent.to_path_buf());
                    }
                    self.select_if_present(p);
                }
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        if self.applied != Some(self.palette) || ctx.style().visuals.dark_mode != self.palette.dark {
            ctx.set_visuals(self.palette.visuals());
            self.applied = Some(self.palette);
        }
        let pal = self.palette;
        let style = ctx.style();
        let gnome_like = matches!(pal.desktop, Desktop::Gnome | Desktop::OtherLinux);
        let line = egui::Stroke::new(1.0_f32, pal.border);

        let title = tab_title(&self.current);
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        let mut actions = Vec::new();
        self.handle_keys(ctx, &mut actions);

        // Avec la barre de titre maison, les fonds sont peints à part pour arrondir les coins
        let csd = self.csd;
        let clear = Color32::TRANSPARENT;
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        // Place réservée AVANT les panneaux : le fond arrondi sera peint dessous, pas par-dessus.
        // Les panneaux d'egui dessinent eux aussi sur le calque d'arrière-plan.
        let bg_slot = csd.then(|| ctx.layer_painter(egui::LayerId::background()).add(egui::Shape::Noop));

        // La barre latérale occupe toute la hauteur, comme dans Nautilus
        let side_rect = egui::SidePanel::left("barre_laterale")
            .frame(
                egui::Frame::side_top_panel(&style)
                    .fill(if csd { clear } else { pal.sidebar })
                    .stroke(egui::Stroke::NONE)
                    .inner_margin(egui::Margin::symmetric(8.0, 8.0)),
            )
            .resizable(true)
            .default_width(250.0)
            .width_range(180.0..=360.0)
            .show(ctx, |ui| {
                self.sidebar_header(ui, &mut actions);
                ui.add_space(10.0);
                self.sidebar(ui, &mut actions);
            })
            .response
            .rect;

        egui::TopBottomPanel::top("barre_outils")
            .frame(
                egui::Frame::side_top_panel(&style)
                    .fill(if csd { clear } else if gnome_like { pal.view } else { pal.headerbar })
                    .stroke(if gnome_like { egui::Stroke::NONE } else { line })
                    .inner_margin(egui::Margin::symmetric(8.0, 8.0)),
            )
            .show(ctx, |ui| self.toolbar(ui, &mut actions));

        let mut preview_rect = None;
        if self.show_preview {
            let r = egui::SidePanel::right("panneau_apercu")
                .frame(
                    egui::Frame::side_top_panel(&style)
                        .fill(if csd { clear } else { pal.window })
                        .stroke(line)
                        .inner_margin(egui::Margin::same(10.0)),
                )
                // Largeur réglée en % de la fenêtre (Préférences), ou en tirant sur le bord
                .resizable(false)
                .exact_width(self.preview_width(ctx, side_rect.width()))
                .show(ctx, |ui| self.preview_panel(ui, &mut actions));
            preview_rect = Some(r.response.rect);
            self.preview_handle(ctx, r.response.rect);
        }

        let central = egui::CentralPanel::default()
            .frame(
                egui::Frame::central_panel(&style)
                    .fill(if csd { clear } else { pal.view })
                    .inner_margin(egui::Margin::same(0.0)),
            )
            .show(ctx, |ui| self.central(ui, &mut actions))
            .response
            .rect;
        self.floating_status(ctx, central);
        self.check_pdf_size(ctx);
        self.jobs_panel(ctx, central, &mut actions);
        self.drag_and_drop(ctx, &mut actions);
        // Fichiers glissés hors de la fenêtre (Windows) : le système prend le relais
        // jusqu'au dépôt dans l'autre application (navigateur, Outlook, Explorateur…)
        if let Some(files) = self.drag_out.take() {
            let n = files.len();
            if crate::dragout::start(frame, &files) {
                self.info(if n == 1 { t!("1 élément copié vers l'autre application").to_string() } else { tf!("{} éléments copiés vers l'autre application", n) });
            }
            // Windows a gardé la souris pendant le glisser : egui n'a pas vu le bouton
            // relâché, on repart d'un pointeur au repos
            ctx.input_mut(|i| i.pointer = Default::default());
        }

        if let Some(slot) = bg_slot {
            // Fenêtre aux coins arrondis avec un fin contour, comme les fenêtres GTK
            let r = if maximized { 0.0 } else { 12.0 };
            let screen = ctx.screen_rect();
            let mut shapes = vec![
                egui::Shape::rect_filled(screen, r, pal.view),
                egui::Shape::rect_filled(side_rect, egui::Rounding { nw: r, sw: r, ne: 0.0, se: 0.0 }, pal.sidebar),
            ];
            if let Some(pr) = preview_rect {
                shapes.push(egui::Shape::rect_filled(pr, egui::Rounding { nw: 0.0, sw: 0.0, ne: 0.0, se: r }, pal.window));
            }
            ctx.layer_painter(egui::LayerId::background()).set(slot, egui::Shape::Vec(shapes));
            if r > 0.0 {
                let fg = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("contour_fenetre")));
                fg.rect_stroke(screen.shrink(0.5), r, egui::Stroke::new(1.0_f32, pal.border));
            }
        }

        self.quicklook_window(ctx, &mut actions);
        self.new_dialog_ui(ctx);
        self.rename_ui(ctx);
        self.conflicts_ui(ctx);
        self.tags_ui(ctx);
        self.tag_manager_ui(ctx);
        tags::save_if_dirty();
        self.confirm_ui(ctx);
        self.cred_ui(ctx);
        self.connect_ui(ctx);
        self.sharepoint_ui(ctx);
        self.cryptomator_ui(ctx);
        self.editors_ui(ctx);
        // Fermeture d'Arbora avec des documents non enregistrés : on demande d'abord
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit_anyway && self.editors_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit_confirm = true;
        }
        self.quit_ui(ctx);
        self.open_with_ui(ctx);
        self.props_ui(ctx);
        self.compress_ui(ctx);
        self.pick_ui(ctx, &mut actions);
        self.side_dialogs_ui(ctx);
        self.prefs_ui(ctx);
        self.about_ui(ctx);

        for a in actions {
            self.apply(ctx, a);
        }

        if self.csd {
            resize_edges(ctx);
        }

        if self.debug {
            let ms = frame_start.elapsed().as_secs_f32() * 1000.0;
            if ms > 16.0 {
                eprintln!(
                    "[fichiers] image lente : {:.0} ms ({} éléments, vue {})",
                    ms,
                    self.entries.len(),
                    match self.view {
                        ViewMode::Grid => "grille",
                        ViewMode::List => "liste",
                        ViewMode::Columns => "colonnes",
                    }
                );
            }
        }

        if let Some((_, _, t)) = &self.status {
            if t.elapsed() < Duration::from_secs(5) {
                ctx.request_repaint_after(Duration::from_millis(500));
            }
        }
    }
}

impl FileManager {
    /// Résultats de la découverte du réseau et des connexions en cours
    fn poll_network(&mut self) {
        let mut found = None;
        if let Some(rx) = &self.net_rx {
            if let Ok(items) = rx.try_recv() {
                found = Some(items);
            }
        }
        if let Some(items) = found {
            self.net_rx = None;
            if self.current == network_path() {
                for it in items {
                    let p = PathBuf::from(&it.uri);
                    if !self.entries.iter().any(|e| e.path == p) {
                        self.entries.push(Entry {
                            path: p,
                            key: crate::natural::sort_key(&it.name),
                            name: it.name,
                            is_dir: true,
                            hidden: false,
                            is_symlink: false,
                            size: 0,
                            child_count: None,
                            modified: None,
                            kind: FileKind::Folder,
                            tags: Vec::new(),
                        });
                    }
                }
            }
        }
        let mut done = None;
        if let Some(rx) = &self.mount_rx {
            if let Ok(r) = rx.try_recv() {
                done = Some(r);
            }
        }
        if let Some((uri, r)) = done {
            self.mount_rx = None;
            self.mounting = None;
            let secret = self.pending_secret.take();
            match r {
                Ok(p) => {
                    // Mot de passe juste : il peut aller dans le trousseau
                    if let Some((u, user, pw)) = secret {
                        std::thread::spawn(move || {
                            if let Err(e) = network::store_password(&u, &user, &pw) {
                                eprintln!("Trousseau : {e}");
                            }
                        });
                    }
                    self.side_dirty = true;
                    self.navigate(p);
                }
                Err(e) if network::needs_password(&e) => {
                    let saved = self.servers.iter().find(|s| s.uri() == uri);
                    let user = saved.map(|s| s.user.clone()).filter(|u| !u.is_empty());
                    let domain = saved.map(|s| s.domain.clone()).filter(|d| !d.is_empty());
                    self.cred_dialog = Some(CredDialog {
                        remember: saved.is_some() && network::keyring_available(),
                        user: user.unwrap_or_else(|| std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default()),
                        domain: domain.unwrap_or_else(|| "WORKGROUP".into()),
                        uri,
                        password: String::new(),
                        focus: true,
                    });
                }
                Err(e) => self.error(tf!("Connexion impossible : {}", e)),
            }
        }
    }

    /// « Se connecter à un serveur », en haut de la vue Réseau
    fn network_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            if ui.button(t!("Nouvelle connexion…")).on_hover_text(t!("SMB, SSH, FTP, WebDAV, NFS… avec identifiants")).clicked() {
                actions.push(Action::Connect(None));
            }
            if sharepoint::supported()
                && ui.button(t!("SharePoint…")).on_hover_text(t!("Monter un site SharePoint (Microsoft 365) comme un dossier")).clicked()
            {
                actions.push(Action::SpAdd);
            }
            ui.add_space(8.0);
            ui.label(RichText::new(t!("ou adresse")).weak());
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.server_addr)
                    .id(server_id())
                    .hint_text("smb://serveur/partage")
                    .desired_width(300.0),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let addr = self.server_addr.trim().to_string();
            if (ui.button(t!("Se connecter")).clicked() || enter) && !addr.is_empty() {
                let uri = if addr.contains("://") { addr } else { format!("smb://{addr}") };
                // Une adresse avec utilisateur (sftp://marc@serveur) ouvre la fenêtre complète
                if uri.split("://").nth(1).map_or(false, |r| r.split('/').next().unwrap_or("").contains('@')) {
                    actions.push(Action::Connect(Some(uri)));
                } else {
                    actions.push(Action::Mount(uri));
                }
            }
            if let Some(u) = &self.mounting {
                ui.spinner();
                ui.label(RichText::new(tf!("Connexion à {}…", u)).weak());
            } else if let Some(name) = self.sp_busy.iter().next() {
                ui.spinner();
                ui.label(RichText::new(tf!("Montage de « {} »…", name)).weak());
            }
        });
        ui.add_space(6.0);
        ui.separator();
    }

    fn cred_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.cred_dialog.take() else { return };
        let smb = d.uri.starts_with("smb://");
        let keyring = network::keyring_available();
        let heading = tf!("Identifiants pour {}", short_middle(&d.uri, 40));
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "identifiants",
                heading: &heading,
                body: t!("Le serveur demande un nom d'utilisateur et un mot de passe."),
                buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Se connecter"), dialog::Look::Suggested)],
                cancel: 0,
                default: Some(1),
            },
            |ui| {
                credential_fields(ui, &mut d.user, smb.then_some(&mut d.domain), &mut d.password, &mut d.focus);
                if keyring {
                    ui.checkbox(&mut d.remember, t!("Mémoriser le mot de passe dans le trousseau"));
                }
            },
        );
        match answer {
            Some(1) => {
                if d.remember && keyring {
                    self.pending_secret = Some((d.uri.clone(), d.user.clone(), d.password.clone()));
                }
                let cred = network::Credentials {
                    user: d.user.clone(),
                    domain: d.domain.clone(),
                    password: std::mem::take(&mut d.password),
                };
                self.start_mount(d.uri.clone(), Some(cred));
            }
            Some(_) => {}
            None => self.cred_dialog = Some(d),
        }
    }

    /// Fenêtre « Se connecter à un serveur »
    fn connect_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.connect.take() else { return };
        let keyring = network::keyring_available();
        let heading = if d.editing.is_some() { t!("Modifier la connexion") } else { t!("Se connecter à un serveur") };
        let answer = dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "connexion",
                heading,
                body: "",
                buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Se connecter"), dialog::Look::Suggested)],
                cancel: 0,
                default: Some(1),
            },
            |ui| {
                let s = &mut d.server;
                egui::Grid::new("connexion").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label(t!("Protocole"));
                    egui::ComboBox::from_id_salt("protocole").selected_text(s.protocol.label()).width(220.0).show_ui(ui, |ui| {
                        for p in network::Protocol::ALL.into_iter().filter(|p| p.supported()) {
                            ui.selectable_value(&mut s.protocol, p, p.label());
                        }
                    });
                    ui.end_row();
                    ui.label(t!("Serveur"));
                    let r = ui.add(egui::TextEdit::singleline(&mut s.host).hint_text(t!("nom ou adresse IP")).desired_width(220.0));
                    if d.focus {
                        r.request_focus();
                        d.focus = false;
                    }
                    ui.end_row();
                    ui.label(t!("Port"));
                    ui.add(egui::TextEdit::singleline(&mut d.port).hint_text(s.protocol.default_port().to_string()).desired_width(80.0));
                    ui.end_row();
                    ui.label(if s.protocol == network::Protocol::Smb { t!("Partage") } else { t!("Dossier") });
                    ui.add(egui::TextEdit::singleline(&mut s.path).hint_text(s.protocol.path_hint()).desired_width(220.0));
                    ui.end_row();
                    ui.label(t!("Nom affiché"));
                    ui.add(egui::TextEdit::singleline(&mut s.name).hint_text(t!("facultatif")).desired_width(220.0));
                    ui.end_row();
                });
                ui.add_space(6.0);
                let can_anonymous = matches!(s.protocol, network::Protocol::Smb | network::Protocol::Ftp | network::Protocol::WebDav | network::Protocol::WebDavs);
                if can_anonymous {
                    ui.checkbox(&mut d.anonymous, t!("Connexion anonyme (invité)"));
                } else {
                    d.anonymous = false;
                }
                if !d.anonymous {
                    let mut no_focus = false;
                    let domain = if s.protocol.has_domain() { Some(&mut s.domain) } else { None };
                    credential_fields(ui, &mut s.user, domain, &mut d.password, &mut no_focus);
                }
                ui.add_space(4.0);
                ui.checkbox(&mut d.save, t!("Enregistrer ce serveur dans la vue Réseau"));
                if keyring && !d.anonymous {
                    ui.checkbox(&mut d.remember, t!("Mémoriser le mot de passe dans le trousseau"));
                }
                s.port = d.port.trim().parse().ok();
                ui.label(RichText::new(s.uri()).weak().small());
            },
        );
        match answer {
            Some(1) if !d.server.host.trim().is_empty() => {
                let mut s = d.server.clone();
                s.host = s.host.trim().to_string();
                if d.anonymous {
                    s.user.clear();
                }
                let uri = s.uri();
                if d.save {
                    match d.editing.as_ref().and_then(|old| self.servers.iter().position(|x| x.uri() == *old)) {
                        Some(i) => self.servers[i] = s.clone(),
                        None if !self.servers.iter().any(|x| x.uri() == uri) => self.servers.push(s.clone()),
                        None => {}
                    }
                    self.save_servers();
                }
                if d.anonymous {
                    self.start_mount(uri, None);
                } else {
                    if d.remember && keyring && !d.password.is_empty() {
                        self.pending_secret = Some((uri.clone(), s.user.clone(), d.password.clone()));
                    }
                    let cred = network::Credentials {
                        user: s.user.clone(),
                        domain: if s.domain.is_empty() { "WORKGROUP".into() } else { s.domain.clone() },
                        password: std::mem::take(&mut d.password),
                    };
                    self.start_mount(uri, Some(cred));
                }
                if self.current == network_path() {
                    self.reload();
                }
            }
            Some(1) => self.connect = Some(d),
            Some(_) => {}
            None => self.connect = Some(d),
        }
    }

    /// Applique les réglages GNOME et Nautilus lus avec gsettings.
    fn apply_gnome(&mut self, ctx: &egui::Context) {
        let Some(g) = self.prefs.gnome.clone() else {
            return;
        };
        self.apply_gs(ctx, g);
    }

    /// Réglages communs hors GNOME : ceux du fichier de préférences
    fn local_gs(&self) -> gnome::GnomeSettings {
        let mut g = self.gs.clone();
        Shared::from_settings(&self.settings).to_gs(&mut g);
        g
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&settings_path()) {
            eprintln!("Préférences non enregistrées : {e}");
        }
    }

    fn apply_gs(&mut self, ctx: &egui::Context, g: gnome::GnomeSettings) {
        let first = !self.gs_applied;
        let old = std::mem::replace(&mut self.gs, g.clone());
        self.gs_applied = true;
        let mut reload = false;
        if first || old.show_hidden != g.show_hidden {
            self.show_hidden = g.show_hidden;
            reload = true;
        }
        // Tri par défaut de Nautilus, sauf si un tri a été choisi dans Arbora
        let own_sort = SortChain::parse(&self.settings.sort).is_some();
        if !own_sort && (first || old.sort != g.sort || old.sort_reverse != g.sort_reverse) {
            self.sort = nautilus_sort(&g);
            reload = true;
        }
        if first || old.dirs_first != g.dirs_first {
            reload = true;
        }
        if first || old.grid_view != g.grid_view {
            self.view = default_view(&self.settings, g.grid_view);
        }
        if first || old.font != g.font {
            let name = g.font.as_ref().map(|f| f.0.clone());
            theme::install_system_fonts(ctx, self.desktop, name.as_deref());
            apply_text_size(ctx, g.font.as_ref().map(|f| f.1).unwrap_or(11.0));
        }
        if first || old.text_scale != g.text_scale {
            ctx.set_zoom_factor(g.text_scale);
        }
        // Double clic au rythme du système (egui : 0,3 s ; GNOME : 0,4 s ; Windows :
        // 0,5 s) : un double clic un peu lent n'est plus pris pour deux clics simples
        if first || old.double_click_ms != g.double_click_ms {
            let ms = system_double_click_ms(&g).clamp(200, 1500);
            ctx.options_mut(|o| {
                o.input_options.max_double_click_delay = ms as f64 / 1000.0;
                // egui ne compte plus un clic tenu plus de 0,8 s : il devient un
                // glisser, et un clic un peu lent ne faisait rien. Le glisser
                // démarre toujours dès que la souris bouge.
                o.input_options.max_click_duration = 2.0;
            });
        }
        self.thumbs.enabled = g.thumbnails != gnome::ThumbPolicy::Never;
        if old.remember_recent != g.remember_recent {
            self.side_dirty = true;
        }
        if reload {
            self.reload();
        }
    }

    /// Bulle flottante en bas à droite, comme Nautilus
    /// Fenêtre Préférences. Chaque changement s'applique tout de suite.
    /// Fenêtre « À propos » : nom, version, auteur, licence (GPL-3.0)
    fn about_ui(&mut self, ctx: &egui::Context) {
        if !self.about {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new(t!("À propos d'Arbora"))
            .id(egui::Id::new("a_propos"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(440.0);
                let weak = ui.visuals().weak_text_color();
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    ui.add(
                        egui::Image::from_bytes("bytes://arbora-256.png", include_bytes!("../packaging/icons/arbora-256.png"))
                            .fit_to_exact_size(Vec2::splat(80.0)),
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new(APP_NAME).size(22.0).strong());
                    ui.label(RichText::new(tf!("Version {}", env!("CARGO_PKG_VERSION"))).color(weak));
                    ui.label(RichText::new(format!("© 2026 {AUTHOR}")).color(weak));
                });
                ui.add_space(10.0);
                ui.label(t!("Arbora est un gestionnaire de fichiers écrit en Rust par Roberto Segalla (RSE). Il privilégie la rapidité, la sûreté mémoire et une gestion simple de vos dossiers et arborescences."));
                ui.add_space(10.0);
                ui.label(RichText::new(t!("Licence open source (GPL-3.0)")).strong());
                ui.add_space(2.0);
                ui.label(t!("Ce logiciel est distribué sous licence GNU General Public License v3.0 (GPL-3.0). Vous êtes libre de l'utiliser, d'étudier son code, de le modifier et de le redistribuer, à condition que toute version modifiée ou dérivée soit également distribuée sous licence GPL-3.0 et accompagnée de son code source."));
                ui.add_space(6.0);
                ui.label(t!("Le logiciel est fourni « en l'état », sans garantie d'aucune sorte, et son auteur décline toute responsabilité en cas de dommage lié à son utilisation. Les bibliothèques tierces conservent leurs propres licences open source."));
                ui.add_space(6.0);
                ui.hyperlink_to(t!("Texte complet de la licence"), "https://www.gnu.org/licenses/gpl-3.0.html");
                ui.add_space(10.0);
                ui.vertical_centered(|ui| {
                    if ui.button(t!("Fermer")).clicked() {
                        close = true;
                    }
                });
                ui.add_space(4.0);
            });
        if !open || close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.about = false;
        }
    }

    fn prefs_ui(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.prefs_win.take() else { return };
        let before_shared = w.shared.clone();
        let before = w.settings.clone();
        let gnome = self.prefs.gnome.is_some();
        let mut open = true;
        let mut try_term = false;
        let mut reset = false;
        let mut manage_tags = false;
        // Dossier affiché, pour « Ajouter le dossier affiché » de la recherche « Partout »
        let cur_dir = self.current.clone();
        let auto_name = apps::terminal().map(|t| t.name).unwrap_or_else(|| t!("aucun trouvé").into());

        egui::Window::new(t!("Préférences"))
            .collapsible(false)
            .resizable(true)
            .default_size([560.0, 600.0])
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
                    let group = |ui: &mut egui::Ui, title: &str| {
                        ui.add_space(10.0);
                        ui.label(RichText::new(title).strong());
                        ui.add_space(2.0);
                    };

                    group(ui, t!("Général"));
                    egui::Grid::new("prefs_general").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                        // Langue : celle du système par défaut ; les noms des langues
                        // restent dans leur propre langue, pour qu'on retrouve la sienne
                        ui.label(t!("Langue"));
                        let system = tf!("Langue du système ({})", crate::i18n::system().native_name());
                        let shown = crate::i18n::Lang::from_code(&w.settings.language).map_or(system.clone(), |l| l.native_name().to_string());
                        egui::ComboBox::from_id_salt("prefs_langue").selected_text(shown).show_ui(ui, |ui| {
                            ui.selectable_value(&mut w.settings.language, String::new(), system);
                            for l in crate::i18n::Lang::ALL {
                                ui.selectable_value(&mut w.settings.language, l.code().to_string(), l.native_name());
                            }
                        });
                        ui.end_row();

                        ui.label(t!("Terminal"));
                        let st = &mut w.settings;
                        let current = match st.terminal.as_str() {
                            "" => tf!("Automatique ({})", auto_name),
                            "custom" => t!("Commande personnalisée").to_string(),
                            id => w.terminals.iter().find(|t| t.program.ends_with(id) || t.name.to_lowercase() == id).map(|t| t.name.clone()).unwrap_or_else(|| id.to_string()),
                        };
                        egui::ComboBox::from_id_salt("prefs_terminal").selected_text(current).width(260.0).show_ui(ui, |ui| {
                            ui.selectable_value(&mut st.terminal, String::new(), tf!("Automatique ({})", auto_name));
                            for t in &w.terminals {
                                let id = terminal_id(t);
                                ui.selectable_value(&mut st.terminal, id, t.name.clone());
                            }
                            ui.selectable_value(&mut st.terminal, "custom".to_string(), t!("Commande personnalisée"));
                        });
                        ui.end_row();
                        if st.terminal == "custom" {
                            ui.label(t!("Commande"));
                            ui.add(
                                egui::TextEdit::singleline(&mut st.terminal_cmd)
                                    .hint_text("flatpak run com.mitchellh.ghostty --working-directory=%d")
                                    .desired_width(320.0),
                            );
                            ui.end_row();
                            ui.label("");
                            ui.label(RichText::new(t!("%d est remplacé par le dossier ouvert.")).weak().small());
                            ui.end_row();
                        }
                        ui.label("");
                        ui.horizontal(|ui| {
                            if ui.button(t!("Essayer")).clicked() {
                                try_term = true;
                            }
                            match &w.test {
                                Some(Ok(())) => {
                                    ui.label(RichText::new(t!("Terminal ouvert")).weak());
                                }
                                Some(Err(e)) => {
                                    ui.colored_label(ui.visuals().error_fg_color, e);
                                }
                                None => {}
                            }
                        });
                        ui.end_row();

                        ui.label(t!("Au démarrage, ouvrir"));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut st.start_last, false, t!("le dossier personnel"));
                            ui.radio_value(&mut st.start_last, true, t!("le dernier dossier"));
                        });
                        ui.end_row();
                        ui.label(t!("Aperçu"));
                        ui.checkbox(&mut st.show_preview, t!("Afficher le panneau d'aperçu à l'ouverture"));
                        ui.end_row();
                        ui.label(t!("Largeur de l'aperçu"));
                        ui.add(egui::Slider::new(&mut st.preview_pct, 15.0..=70.0).step_by(1.0).suffix(" %"));
                        ui.end_row();
                        ui.label(t!("Corbeille"));
                        ui.checkbox(&mut st.confirm_trash, t!("Demander avant de mettre à la corbeille"));
                        ui.end_row();
                        ui.label(t!("Fichiers texte"));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut st.text_editor, "systeme".to_string(), t!("Application du système"));
                            ui.radio_value(&mut st.text_editor, "arbora".to_string(), t!("Éditeur d'Arbora"));
                        });
                        ui.end_row();
                        ui.label(t!("Double clic sur une archive"));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut st.archive_open, "demander".to_string(), t!("Demander"));
                            ui.radio_value(&mut st.archive_open, "extraire".to_string(), t!("Extraire"));
                            ui.radio_value(&mut st.archive_open, "ouvrir".to_string(), t!("Ouvrir"));
                        });
                        ui.end_row();
                        ui.label(t!("Étiquettes"));
                        if ui.button(t!("Gérer les étiquettes…")).clicked() {
                            manage_tags = true;
                        }
                        ui.end_row();

                        // Recherche « Partout » : dossiers parcourus et dossiers ignorés
                        ui.label(t!("Recherche « Partout »"));
                        ui.vertical(|ui| {
                            let mut remove = None;
                            if st.search_roots.is_empty() {
                                ui.label(RichText::new(t!("Dossier personnel")).weak());
                            }
                            for (i, r) in st.search_roots.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    if ui.small_button(t!("Retirer")).clicked() {
                                        remove = Some(i);
                                    }
                                    ui.label(short_middle(&r.display().to_string(), 46)).on_hover_text(r.display().to_string());
                                });
                            }
                            if let Some(i) = remove {
                                st.search_roots.remove(i);
                            }
                            let can_add = cur_dir.is_dir() && !st.search_roots.contains(&cur_dir);
                            if ui.add_enabled(can_add, egui::Button::new(t!("Ajouter le dossier affiché"))).clicked() {
                                st.search_roots.push(cur_dir.clone());
                            }
                        });
                        ui.end_row();
                        ui.label(t!("Dossiers ignorés"));
                        ui.add(egui::TextEdit::singleline(&mut st.search_exclude).hint_text("node_modules, Calibre").desired_width(280.0))
                            .on_hover_text(t!("Noms de dossiers séparés par des virgules, jamais parcourus par la recherche"));
                        ui.end_row();
                    });

                    group(ui, t!("Affichage"));
                    if gnome {
                        ui.label(RichText::new(t!("Réglages communs avec GNOME Fichiers (Nautilus) : ils changent aussi dans Nautilus.")).weak().small());
                    }
                    let sh = &mut w.shared;
                    egui::Grid::new("prefs_vue").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                        ui.label(t!("Vue par défaut"));
                        ui.horizontal(|ui| {
                            // Grille et liste sont communes avec Nautilus ; les colonnes
                            // sont propres à Arbora (Nautilus n'en a pas)
                            let mut v = default_view(&w.settings, sh.grid_view);
                            ui.radio_value(&mut v, ViewMode::Grid, t!("Grille"));
                            ui.radio_value(&mut v, ViewMode::List, t!("Liste"));
                            ui.radio_value(&mut v, ViewMode::Columns, t!("Colonnes"));
                            w.settings.columns_view = v == ViewMode::Columns;
                            if v != ViewMode::Columns {
                                sh.grid_view = v == ViewMode::Grid;
                            }
                        });
                        ui.end_row();
                        ui.label(t!("Ouvrir les éléments"));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut sh.single_click, false, t!("Double clic"));
                            ui.radio_value(&mut sh.single_click, true, t!("Simple clic"));
                        });
                        ui.end_row();
                        ui.label(t!("Dates"));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut sh.detailed_dates, false, t!("Simples (« Hier »)"));
                            ui.radio_value(&mut sh.detailed_dates, true, t!("Détaillées"));
                        });
                        ui.end_row();
                        ui.label("");
                        ui.vertical(|ui| {
                            ui.checkbox(&mut sh.dirs_first, t!("Dossiers avant les fichiers"));
                            ui.checkbox(&mut sh.show_hidden, t!("Afficher les fichiers cachés"));
                            ui.checkbox(&mut sh.delete_permanently, t!("Proposer « Supprimer définitivement »"));
                        });
                        ui.end_row();
                    });

                    group(ui, t!("Performances"));
                    egui::Grid::new("prefs_perf").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                        ui.label(t!("Miniatures"));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut sh.thumbnails, gnome::ThumbPolicy::Always, t!("Toujours"));
                            ui.radio_value(&mut sh.thumbnails, gnome::ThumbPolicy::LocalOnly, t!("Fichiers locaux"));
                            ui.radio_value(&mut sh.thumbnails, gnome::ThumbPolicy::Never, t!("Jamais"));
                        });
                        ui.end_row();
                        ui.label("");
                        ui.vertical(|ui| {
                            ui.checkbox(&mut sh.item_counts, t!("Compter les éléments des dossiers"));
                            ui.checkbox(&mut w.settings.auto_refresh, t!("Mettre à jour les dossiers automatiquement"));
                        });
                        ui.end_row();
                        ui.label(t!("Vitesse de la molette"));
                        ui.add(egui::Slider::new(&mut w.settings.scroll_speed, 0.5..=5.0).step_by(0.5).suffix(" ×"));
                        ui.end_row();
                    });

                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if ui.button(t!("Valeurs par défaut")).clicked() {
                            reset = true;
                        }
                        ui.label(RichText::new(settings_path().display().to_string()).weak().small());
                    });
                });
            });

        if reset {
            let last = w.settings.last_folder.clone();
            w.settings = Settings { last_folder: last, ..Settings::default() };
            w.shared = Shared::from_settings(&Settings::default());
        }

        // Réglages propres à Arbora
        if w.settings != before {
            if w.settings.columns_view != before.columns_view {
                self.set_view(default_view(&w.settings, w.shared.grid_view));
            }
            let lang_changed = w.settings.language != before.language;
            let term_changed = lang_changed || w.settings.terminal != before.terminal || w.settings.terminal_cmd != before.terminal_cmd;
            if lang_changed {
                // Toute l'interface suit à l'image suivante ; ce qui est gardé en mémoire
                // (barre latérale, aperçu, nom du terminal) est recalculé
                crate::i18n::apply(&w.settings.language);
                self.side_dirty = true;
                self.reload();
            }
            self.settings = Settings { last_folder: self.settings.last_folder.clone(), ..w.settings.clone() };
            if term_changed {
                self.terminal = apps::terminal_for(&self.settings.terminal, &self.settings.terminal_cmd);
                w.test = None;
            }
            // Les curseurs envoient beaucoup de valeurs : on enregistre à la fermeture
            if w.settings.scroll_speed == before.scroll_speed && w.settings.preview_pct == before.preview_pct {
                self.save_settings();
            }
        }
        if try_term {
            let dir = dirs::home_dir().unwrap_or_else(|| self.current.clone());
            w.test = Some(match &self.terminal {
                Some(t) => apps::open_terminal(t, &dir).map_err(|e| tf!("Échec : {}", e)),
                None => Err(t!("Aucun terminal trouvé").into()),
            });
        }

        if manage_tags {
            self.tag_mgr = Some(MgrStep::List(None));
        }

        // Réglages communs avec Nautilus
        if w.shared != before_shared {
            let mut g = self.gs.clone();
            w.shared.to_gs(&mut g);
            if gnome {
                // gsettings dans un fil : la fenêtre ne l'attend pas
                let changes = w.shared.gsettings_changes(&before_shared);
                std::thread::spawn(move || {
                    for (schema, key, value) in changes {
                        gnome::write(schema, key, &value);
                    }
                });
            } else {
                w.shared.to_settings(&mut self.settings);
                self.save_settings();
            }
            // Vue, tri, fichiers cachés… : appliqués aussi à l'affichage en cours
            self.apply_gs(ctx, g);
        }

        if open {
            self.prefs_win = Some(w);
        } else {
            self.save_settings();
        }
    }

    /// Renommer un signet, et confirmer « Vider la corbeille »
    fn side_dialogs_ui(&mut self, ctx: &egui::Context) {
        if let Some(p) = self.confirm_trash.clone() {
            let n = self.targets(&p).len();
            let what = if n == 1 { format!("« {} »", short_middle(&name_of(&p), 40)) } else { tf!("ces {} éléments", n) };
            let heading = tf!("Mettre {} à la corbeille ?", what);
            let answer = dialog::alert(
                ctx,
                &self.palette,
                &dialog::Alert {
                    id: "corbeille",
                    heading: &heading,
                    body: t!("Vous pourrez le récupérer depuis la corbeille, ou avec Ctrl+Z."),
                    buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Mettre à la corbeille"), dialog::Look::Suggested)],
                    cancel: 0,
                    default: Some(1),
                },
                |_| {},
            );
            let (ok, cancel, open) = (answer == Some(1), answer == Some(0), true);
            if ok || cancel || !open {
                self.confirm_trash = None;
            }
            if ok {
                self.trash_confirmed = true;
                self.apply(ctx, Action::Trash(p));
            }
        }
        if let Some((path, mut text, focus)) = self.bm_rename.take() {
            let body = short_middle(&path.display().to_string(), 60);
            let mut focus = focus;
            let answer = dialog::alert(
                ctx,
                &self.palette,
                &dialog::Alert {
                    id: "signet",
                    heading: t!("Renommer le signet"),
                    body: &body,
                    buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Renommer"), dialog::Look::Suggested)],
                    cancel: 0,
                    default: Some(1),
                },
                |ui| {
                    dialog::entry(ui, &mut text, &mut focus, t!("Nom du signet"));
                },
            );
            let (ok, cancel, open) = (answer == Some(1), answer == Some(0), true);
            if ok {
                match edit_bookmarks(&path, Some(text.as_str())) {
                    Ok(()) => self.side_dirty = true,
                    Err(e) => self.error(tf!("Signets : {}", e)),
                }
            } else if open && !cancel {
                self.bm_rename = Some((path, text, false));
            }
        }

        if self.confirm_empty {
            let answer = dialog::alert(
                ctx,
                &self.palette,
                &dialog::Alert {
                    id: "vider",
                    heading: t!("Vider la corbeille ?"),
                    body: t!("Tous les éléments de la corbeille seront supprimés définitivement."),
                    buttons: &[(t!("Annuler"), dialog::Look::Normal), (t!("Vider la corbeille"), dialog::Look::Destructive)],
                    cancel: 0,
                    default: None,
                },
                |_| {},
            );
            let (ok, cancel, open) = (answer == Some(1), answer == Some(0), true);
            if ok || cancel || !open {
                self.confirm_empty = false;
            }
            if ok {
                match fs_ops::empty_trash() {
                    Ok(n) => {
                        // Les annulations vers la corbeille n'ont plus d'objet
                        self.undo.retain(|u| !matches!(u, ops::Undo::Trashed(_)));
                        if self.in_trash() {
                            self.selected = None;
                            self.multi.clear();
                            self.reload();
                        }
                        self.info(if n == 1 { t!("Corbeille vidée (1 élément)").to_string() } else { tf!("Corbeille vidée ({} éléments)", n) });
                    }
                    Err(e) => self.error(tf!("Impossible de vider la corbeille : {}", e)),
                }
            }
        }
    }

    fn pick_ui(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(mut d) = self.pick.take() else { return };
        let mut open = true;
        let mut go: Option<PathBuf> = None;
        let mut done = false;
        let mut cancel = false;
        let title = if d.extract {
            t!("Extraire vers…")
        } else if d.kind == ops::OpKind::Move {
            t!("Déplacer vers…")
        } else {
            t!("Copier vers…")
        };
        let places: Vec<(String, PathBuf)> = self
            .side_items
            .1
            .iter()
            .filter(|i| i.path.is_dir() && !matches_virtual(&i.path) && fs_ops::trash_files_dir().map_or(true, |t| i.path != t))
            .map(|i| (i.label.clone(), i.path.clone()))
            .collect();
        egui::Window::new(title)
            .collapsible(false)
            .resizable(true)
            .default_size([560.0, 420.0])
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                let what = if d.sources.len() == 1 {
                    format!("« {} »", short_middle(&name_of(&d.sources[0]), 40))
                } else {
                    tf!("{} éléments", d.sources.len())
                };
                ui.label(RichText::new(what).weak());
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let up = ui.add_enabled(d.dir.parent().is_some(), egui::Button::new("⬆")).on_hover_text(t!("Dossier parent"));
                    if up.clicked() {
                        go = d.dir.parent().map(Path::to_path_buf);
                    }
                    let r = ui.add(egui::TextEdit::singleline(&mut d.path_text).desired_width(f32::INFINITY));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        let p = PathBuf::from(expand_tilde(d.path_text.trim()));
                        if p.is_dir() {
                            go = Some(p);
                        }
                    }
                });
                ui.add_space(6.0);
                let h = ui.available_height() - 40.0;
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(160.0);
                        egui::ScrollArea::vertical().id_salt("pick_lieux").max_height(h).show(ui, |ui| {
                            for (label, p) in &places {
                                if ui.selectable_label(d.dir == *p, label.as_str()).clicked() {
                                    go = Some(p.clone());
                                }
                            }
                        });
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        egui::ScrollArea::vertical().id_salt("pick_dossiers").max_height(h).auto_shrink([false, false]).show(ui, |ui| {
                            if d.subdirs.is_empty() {
                                ui.label(RichText::new(t!("Aucun sous-dossier")).weak());
                            }
                            for p in &d.subdirs {
                                let excluded = d.sources.contains(p);
                                let r = ui.add_enabled(!excluded, egui::SelectableLabel::new(false, format!("📁  {}", name_of(p))));
                                if r.double_clicked() || r.clicked() {
                                    go = Some(p.clone());
                                }
                            }
                        });
                    });
                });
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if d.extract {
                        t!("Extraire ici")
                    } else if d.kind == ops::OpKind::Move {
                        t!("Déplacer ici")
                    } else {
                        t!("Copier ici")
                    };
                    if ui.button(format!("  {label}  ")).clicked() {
                        done = true;
                    }
                    if ui.button(t!("Annuler")).clicked() {
                        cancel = true;
                    }
                });
            });
        if let Some(p) = go {
            pick_go(&mut d, p);
        }
        if done {
            if d.extract {
                if let Some(src) = d.sources.into_iter().next() {
                    actions.push(Action::Extract(src, archive::Into_::Smart, Some(d.dir)));
                }
            } else {
                actions.push(Action::Transfer(d.kind, d.sources, d.dir));
            }
        } else if open && !cancel {
            self.pick = Some(d);
        }
    }

    /// Progression des copies en cours, en bas à gauche de la zone des fichiers
    fn jobs_panel(&self, ctx: &egui::Context, area: Rect, actions: &mut Vec<Action>) {
        if self.jobs.is_empty() && self.tasks.is_empty() && self.tag_job.is_none() && self.suggest_job.is_none() {
            return;
        }
        let pal = self.palette;
        egui::Area::new(egui::Id::new("operations"))
            .order(egui::Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(area.left_bottom() + vec2(10.0, -10.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(if pal.dark { pal.headerbar } else { pal.view })
                    .stroke(egui::Stroke::new(1.0_f32, pal.border))
                    .rounding(pal.radius * 2.0)
                    .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                    .show(ui, |ui| {
                        ui.set_width(300.0);
                        for j in &self.jobs {
                            let done = j.run.progress.load(std::sync::atomic::Ordering::Relaxed);
                            let total = j.run.total.load(std::sync::atomic::Ordering::Relaxed);
                            ui.label(RichText::new(short_middle(&j.run.label, 44)).color(pal.text));
                            if total > 0 {
                                ui.add(egui::ProgressBar::new(j.run.fraction()).desired_height(6.0));
                                let txt = tf!("{} sur {}", fs_ops::human_size(done), fs_ops::human_size(total));
                                ui.label(RichText::new(txt).weak().small());
                            } else {
                                // Taille inconnue (déplacement, ou calcul en cours)
                                ui.add(egui::ProgressBar::new(0.0).desired_height(6.0).animate(true));
                                if done > 0 {
                                    ui.label(RichText::new(fs_ops::human_size(done)).weak().small());
                                }
                            }
                            ui.add_space(4.0);
                        }
                        for t in &self.tasks {
                            ui.label(RichText::new(&t.label).color(pal.text));
                            ui.add(egui::ProgressBar::new(0.0).desired_height(6.0).animate(true));
                            ui.add_space(4.0);
                        }
                        if !self.jobs.is_empty() && ui.button(t!("Annuler")).clicked() {
                            actions.push(Action::CancelOps);
                        }
                        if let Some(j) = &self.suggest_job {
                            let done = j.done.load(std::sync::atomic::Ordering::Relaxed);
                            let total = j.total.load(std::sync::atomic::Ordering::Relaxed);
                            ui.label(RichText::new(t!("Recherche d'étiquettes à suggérer")).color(pal.text));
                            if total > 0 {
                                ui.add(egui::ProgressBar::new(done as f32 / total as f32).desired_height(6.0));
                                ui.label(RichText::new(tf!("{} sur {}", done, total)).weak().small());
                            } else {
                                ui.add(egui::ProgressBar::new(0.0).desired_height(6.0).animate(true));
                            }
                            if ui.button(t!("Annuler")).clicked() {
                                actions.push(Action::CancelSuggest);
                            }
                        }
                        if let Some(j) = &self.tag_job {
                            let done = j.done.load(std::sync::atomic::Ordering::Relaxed);
                            ui.label(RichText::new(short_middle(&j.label, 44)).color(pal.text));
                            let total = j.total.load(std::sync::atomic::Ordering::Relaxed);
                            ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).desired_height(6.0));
                            ui.label(RichText::new(tf!("{} sur {}", done, total)).weak().small());
                            if ui.button(t!("Annuler")).clicked() {
                                actions.push(Action::CancelTagJob);
                            }
                        }
                    });
            });
        if !self.tasks.is_empty() || self.tag_job.is_some() || self.suggest_job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// Fin d'un glisser-déposer interne, étiquette sous le pointeur, dépôt depuis
    /// d'autres applications
    fn drag_and_drop(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let (released, pos, copy) = ctx.input(|i| (i.pointer.any_released(), i.pointer.hover_pos(), i.modifiers.command));
        if let Some(d) = self.dragging.clone() {
            // Windows : le pointeur sort de la fenêtre, bouton toujours enfoncé. Le
            // glisser-déposer passe au système pour atteindre les autres applications.
            let outside = pos.map_or(true, |p| !ctx.screen_rect().shrink(2.0).contains(p));
            if crate::dragout::supported() && !released && outside && ctx.input(|i| i.pointer.any_down()) {
                self.dragging = None;
                self.drop_target = None;
                self.drag_out = Some(d);
            } else if released || !ctx.input(|i| i.pointer.any_down()) {
                if let Some(name) = self.drop_target.as_deref().and_then(tags::tag_of_path) {
                    // Déposé sur une étiquette : on étiquette, rien ne bouge
                    self.drop_target = None;
                    actions.push(Action::AddTag(d.clone(), name));
                } else if let Some(t) = self.drop_target.take() {
                    let kind = if copy || !d.iter().all(|s| same_device(s, &t)) { ops::OpKind::Copy } else { ops::OpKind::Move };
                    actions.push(Action::Transfer(kind, d, t));
                }
                self.dragging = None;
            } else if let Some(pos) = pos {
                ctx.set_cursor_icon(if self.drop_target.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::NoDrop });
                let text = if d.len() == 1 { short_middle(&name_of(&d[0]), 36) } else { tf!("{} éléments", d.len()) };
                let text = if copy { format!("+ {text}") } else { text };
                let pal = self.palette;
                egui::Area::new(egui::Id::new("etiquette_glisser"))
                    .order(egui::Order::Tooltip)
                    .fixed_pos(pos + vec2(14.0, 10.0))
                    .interactable(false)
                    .show(ctx, |ui| {
                        egui::Frame::none()
                            .fill(pal.accent)
                            .rounding(pal.radius)
                            .inner_margin(egui::Margin::symmetric(10.0, 4.0))
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(text).color(Color32::WHITE)).extend());
                            });
                    });
            }
        }

        // Fichiers déposés depuis une autre application : copiés dans le dossier affiché
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if !dropped.is_empty() {
            if self.is_virtual() || self.in_trash() {
                self.error(t!("Impossible de déposer des fichiers ici"));
            } else {
                actions.push(Action::Transfer(ops::OpKind::Copy, dropped, self.current.clone()));
            }
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering && !self.is_virtual() {
            let screen = ctx.screen_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("depot_externe")));
            painter.rect_filled(screen.shrink(8.0), 12.0, self.palette.accent.gamma_multiply(0.12));
            painter.rect_stroke(screen.shrink(8.0), 12.0, egui::Stroke::new(2.0_f32, self.palette.accent));
            painter.text(
                screen.center(),
                Align2::CENTER_CENTER,
                tf!("Déposer pour copier dans « {} »", tab_title(&self.current)),
                FontId::proportional(18.0),
                self.palette.text,
            );
        }
    }

    /// Page PDF affichée à une autre taille que celle de son rendu (fenêtre agrandie,
    /// aperçu rapide ouvert, écran à 125 %…) : nouveau rendu à la taille exacte
    /// Largeur du panneau d'aperçu en points : pourcentage de la fenêtre, en laissant
    /// au moins 320 points à la liste des fichiers
    fn preview_width(&self, ctx: &egui::Context, side: f32) -> f32 {
        let total = ctx.screen_rect().width();
        let max = (total - side - 320.0).max(200.0);
        (total * self.settings.preview_pct / 100.0).clamp(200.0, max)
    }

    /// Poignée sur le bord gauche du panneau d'aperçu : la largeur suit la souris et
    /// devient le nouveau pourcentage
    fn preview_handle(&mut self, ctx: &egui::Context, panel: Rect) {
        if self.prefs_win.is_some() || self.confirm_delete.is_some() {
            return;
        }
        let total = ctx.screen_rect().width().max(1.0);
        let mut released = false;
        egui::Area::new(egui::Id::new("poignee_apercu"))
            .order(egui::Order::Middle)
            .movable(false)
            .fixed_pos(pos2(panel.left() - 4.0, panel.top()))
            .show(ctx, |ui| {
                let (_, resp) = ui.allocate_exact_size(vec2(8.0, panel.height()), Sense::drag());
                if resp.hovered() || resp.dragged() {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                if resp.dragged() {
                    if let Some(p) = resp.interact_pointer_pos() {
                        let right = ctx.screen_rect().right();
                        self.settings.preview_pct = ((right - p.x) / total * 100.0).clamp(15.0, 70.0);
                    }
                }
                released = resp.drag_stopped();
            });
        if released {
            self.save_settings();
        }
    }

    fn check_pdf_size(&mut self, ctx: &egui::Context) {
        let id = egui::Id::new(preview::PDF_PX_ID);
        let Some(want) = ctx.data_mut(|d| d.get_temp::<u32>(id)) else { return };
        ctx.data_mut(|d| d.remove::<u32>(id));
        let Some(p) = &self.preview else { return };
        let preview::Content::Pdf { size, page, .. } = &p.content else { return };
        let (have, page) = (size[0] as f32, *page);
        let off = (have - want as f32).abs() / want.max(1) as f32;
        // Écart sensible, et pas déjà demandé : on évite de relancer à chaque image
        if off > 0.12 && want != self.pdf_px {
            self.pdf_px = want;
            self.request_preview(page);
        } else if self.pdf_px == 0 {
            self.pdf_px = want;
        }
    }

    fn floating_status(&self, ctx: &egui::Context, area: Rect) {
        let pal = self.palette;
        let (text, color) = match &self.status {
            Some((msg, err, t)) if t.elapsed() < Duration::from_secs(5) => (
                msg.clone(),
                if *err { ctx.style().visuals.error_fg_color } else { pal.text },
            ),
            _ if self.multi.len() > 1 => {
                let total: u64 = self.entries.iter().filter(|e| self.multi.contains(&e.path) && !e.is_dir).map(|e| e.size).sum();
                (tf!("{} éléments sélectionnés ({})", self.multi.len(), fs_ops::human_size(total)), pal.text)
            }
            _ => match self.selected_entry() {
                Some(e) => (
                    tf!("« {} » sélectionné ({})", short_middle(&e.name, 40), size_text(e, self.gs.item_counts)),
                    pal.text,
                ),
                None => return,
            },
        };
        egui::Area::new(egui::Id::new("bulle_etat"))
            .order(egui::Order::Foreground)
            .pivot(Align2::RIGHT_BOTTOM)
            .fixed_pos(area.right_bottom() - vec2(10.0, 10.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(if pal.dark { pal.headerbar } else { pal.view })
                    .stroke(egui::Stroke::new(1.0_f32, pal.border))
                    .rounding(pal.radius * 2.0)
                    .inner_margin(egui::Margin::symmetric(14.0, 7.0))
                    .show(ui, |ui| {
                        // Une seule ligne, comme la bulle de Nautilus
                        ui.add(egui::Label::new(RichText::new(text).color(color)).extend());
                    });
            });
    }
}

// ---------------------------------------------------------------------------
// Fonctions de dessin et menus
// ---------------------------------------------------------------------------

struct Columns {
    name_end: f32,
    kind: f32,
    size: f32,
    date: f32,
}

impl Columns {
    fn new(_left: f32, right: f32, show_kind: bool) -> Self {
        let date = right - 140.0;
        let size = date - 110.0;
        let kind = size - 150.0;
        let name_end = if show_kind { kind } else { size } - 10.0;
        Self { name_end, kind, size, date }
    }
}

fn size_text(e: &Entry, counts: bool) -> String {
    if e.is_dir {
        match e.child_count {
            _ if !counts => "-".into(),
            Some(1) => t!("1 élément").into(),
            Some(n) => tf!("{} éléments", n),
            None => "-".into(),
        }
    } else {
        fs_ops::human_size(e.size)
    }
}

/// Textes et icône d'une ligne de la vue liste
struct RowText<'a> {
    icons: &'a Icons,
    date: String,
    size: String,
    /// Vue des résultats de recherche : dossier de l'élément, à la place du type
    location: Option<String>,
    icon: Option<String>,
    icon_size: f32,
    body: f32,
}

/// Dossier d'un résultat de recherche, relatif au dossier de départ (« ./Cours/2024 »)
/// ou au dossier personnel (« ~/Documents »)
fn location_of(p: &Path, base: &Path, mark: &str) -> String {
    let parent = p.parent().unwrap_or(p);
    match parent.strip_prefix(base) {
        Ok(rest) if rest.as_os_str().is_empty() => mark.to_string(),
        Ok(rest) => format!("{mark}/{}", rest.display()),
        Err(_) => parent.display().to_string(),
    }
}

/// Clic simple ou double selon le réglage de Nautilus, Ctrl et Maj pour la sélection multiple
fn item_clicks(resp: &egui::Response, e: &Entry, single_click: bool, actions: &mut Vec<Action>) {
    let m = resp.ctx.input(|i| i.modifiers);
    if resp.clicked() {
        actions.push(Action::Click(e.path.clone(), m.command, m.shift));
    }
    if resp.secondary_clicked() {
        actions.push(Action::Context(e.path.clone()));
    }
    if resp.middle_clicked() && e.is_dir {
        actions.push(Action::NewTab(e.path.clone()));
    }
    if resp.drag_started_by(egui::PointerButton::Primary) {
        actions.push(Action::StartDrag(e.path.clone()));
    }
    let plain = !m.command && !m.shift;
    if plain && ((single_click && resp.clicked()) || (!single_click && resp.double_clicked())) {
        actions.push(Action::Open(e.path.clone()));
    }
}

/// État d'un élément dans le presse-papiers
#[derive(Clone, Copy, PartialEq, Eq)]
enum Clipped {
    No,
    Copied,
    Cut,
}

/// Couleurs des étiquettes, dans l'ordre du Finder (palette de GNOME).
/// 0 : sans couleur.
fn tag_color(c: u8) -> Option<Color32> {
    Some(match c {
        1 => Color32::from_rgb(0x9a, 0x99, 0x96),
        2 => Color32::from_rgb(0x33, 0xd1, 0x7a),
        3 => Color32::from_rgb(0x91, 0x41, 0xac),
        4 => Color32::from_rgb(0x35, 0x84, 0xe4),
        5 => Color32::from_rgb(0xf6, 0xd3, 0x2d),
        6 => Color32::from_rgb(0xe0, 0x1b, 0x24),
        7 => Color32::from_rgb(0xff, 0x78, 0x00),
        // Couleurs en plus (palette de GNOME)
        8 => Color32::from_rgb(0xe6, 0x61, 0x9b),
        9 => Color32::from_rgb(0x21, 0x90, 0xa4),
        10 => Color32::from_rgb(0x98, 0x6a, 0x44),
        11 => Color32::from_rgb(0x26, 0xa2, 0x69),
        12 => Color32::from_rgb(0x1a, 0x5f, 0xb4),
        13 => Color32::from_rgb(0xa5, 0x1d, 0x2d),
        14 => Color32::from_rgb(0xc0, 0x61, 0xcb),
        15 => Color32::from_rgb(0x5e, 0x5c, 0x64),
        _ => return None,
    })
}

fn tag_color_name(c: u8) -> &'static str {
    match c {
        1 => t!("Gris"),
        2 => t!("Vert"),
        3 => t!("Violet"),
        4 => t!("Bleu"),
        5 => t!("Jaune"),
        6 => t!("Rouge"),
        7 => t!("Orange"),
        8 => t!("Rose"),
        9 => t!("Turquoise"),
        10 => t!("Brun"),
        11 => t!("Vert foncé"),
        12 => t!("Bleu foncé"),
        13 => t!("Bordeaux"),
        14 => t!("Lilas"),
        15 => t!("Anthracite"),
        _ => t!("Sans couleur"),
    }
}

/// Étiquettes de statut livrées avec Arbora, dans l'ordre du travail, avec leur couleur
fn status_tags() -> [(&'static str, u8); 5] {
    [
        (t!("Statut/À traiter"), 6),
        (t!("Statut/En attente"), 7),
        (t!("Statut/Fait"), 2),
        (t!("Statut/À conserver"), 4),
        (t!("Statut/Archivé"), 1),
    ]
}

/// Petit triangle de groupe repliable : vers la droite fermé, vers le bas ouvert
/// (dessiné, pas un caractère : certaines polices ne l'ont pas)
fn paint_chevron(ui: &egui::Ui, c: Pos2, open: bool, color: Color32) {
    let s = 4.0;
    let pts = if open {
        vec![pos2(c.x - s, c.y - s * 0.5), pos2(c.x + s, c.y - s * 0.5), pos2(c.x, c.y + s * 0.6)]
    } else {
        vec![pos2(c.x - s * 0.5, c.y - s), pos2(c.x - s * 0.5, c.y + s), pos2(c.x + s * 0.6, c.y)]
    };
    ui.painter().add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
}

/// Une pastille d'étiquette : pleine si elle a une couleur, cerclée sinon
fn paint_tag_dot(ui: &egui::Ui, c: Pos2, r: f32, color: u8) {
    let v = ui.visuals();
    ui.painter().circle_filled(c, r + 1.2, v.panel_fill);
    match tag_color(color) {
        Some(col) => {
            ui.painter().circle_filled(c, r, col);
        }
        None => {
            ui.painter().circle_stroke(c, r - 0.6, egui::Stroke::new(1.2_f32, v.text_color()));
        }
    }
}

/// Pastilles des étiquettes en bas à gauche de l'icône (trois au plus, qui se
/// chevauchent comme dans le Finder). La pastille de copie reste en bas à droite.
fn paint_tag_dots(ui: &egui::Ui, icon: Rect, names: &[String]) {
    if names.is_empty() {
        return;
    }
    let r = (icon.width() * 0.14).clamp(3.5, 7.0);
    let mut x = icon.left() + r;
    let y = icon.bottom() - r;
    // Couleurs lues dans une table en cache (pas de verrou à chaque image)
    for c in names.iter().filter_map(|n| tags::dot_color(n)).take(3) {
        paint_tag_dot(ui, pos2(x, y), r, c);
        x += r * 1.3;
    }
}

/// Choix de couleur : une pastille cliquable par couleur
/// Les 16 couleurs sur deux lignes de 8 (le survol donne le nom)
fn color_choice(ui: &mut egui::Ui, color: &mut u8) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for row in 0..2u8 {
            ui.horizontal(|ui| {
                for c in row * 8..(row * 8 + 8).min(tags::COLORS) {
                    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                    if *color == c {
                        ui.painter().circle_stroke(rect.center(), 10.0, egui::Stroke::new(2.0_f32, ui.visuals().selection.bg_fill));
                    }
                    paint_tag_dot(ui, rect.center(), 7.0, c);
                    // Les couleurs 8 à 15 n'existent pas dans le Finder ni dans Dolphin
                    let tip = if c < 8 {
                        tag_color_name(c).to_string()
                    } else {
                        tf!("{} (reconnue uniquement dans Arbora)", tag_color_name(c))
                    };
                    if resp.on_hover_text(tip).clicked() {
                        *color = c;
                    }
                }
            });
            // Sous la deuxième rangée, rappel qu'elle n'est pas compatible ailleurs
            if row == 1 {
                ui.label(RichText::new(t!("Deuxième rangée : couleurs reconnues uniquement dans Arbora")).small().weak());
            }
        }
    });
}

/// Vérification avant de renommer ou de supprimer : les éléments de l'index, cochés
fn tag_confirm(op: tags::TagOp, from_list: bool) -> TagConfirm {
    let found = tags::indexed(&op).into_iter().map(|p| (p, true)).collect();
    TagConfirm { op, found, roots: tags::scan_roots(), scan: None, from_list }
}

/// Dialogue des étiquettes : état de départ de chaque étiquette connue
fn tag_dialog_for(paths: Vec<PathBuf>) -> TagDialog {
    let current: Vec<Vec<String>> = paths.iter().map(|p| tags::read(p)).collect();
    let rows = tags::visible_defs()
        .into_iter()
        .map(|d| {
            let n = current.iter().filter(|v| v.iter().any(|t| tags::same(t, &d.name))).count();
            let before = if n == 0 { 0 } else if n == paths.len() { 2 } else { 1 };
            TagRow { name: d.name, color: d.color, before, now: before }
        })
        .collect();
    let has_dir = paths.iter().any(|p| p.is_dir());
    TagDialog { paths, rows, new_name: String::new(), new_color: 0, focus: true, recursive: false, has_dir }
}

/// Menu d'une étiquette de la barre latérale : ouvrir, couleur, supprimer
fn tag_side_menu(ui: &mut egui::Ui, def: &tags::TagDef, actions: &mut Vec<Action>) {
    menu_style(ui);
    let p = tags::tag_path(&def.name);
    if mitem(ui, t!("Ouvrir"), "", true) {
        actions.push(Action::Navigate(p.clone()));
    }
    if mitem(ui, t!("Ouvrir dans un nouvel onglet"), "", true) {
        actions.push(Action::NewTab(p));
    }
    msep(ui);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        let mut c = def.color;
        color_choice(ui, &mut c);
        if c != def.color {
            actions.push(Action::TagColor(def.name.clone(), c));
            ui.close_menu();
        }
    });
    msep(ui);
    if mitem(ui, t!("Renommer ou fusionner…"), "", true) {
        actions.push(Action::RenameTag(def.name.clone()));
    }
    if mitem(ui, t!("Masquer"), "", true) {
        actions.push(Action::HideTag(def.name.clone(), true));
    }
    if mitem(ui, t!("Supprimer l'étiquette…"), "", true) {
        actions.push(Action::DeleteTag(def.name.clone()));
    }
    msep(ui);
    if mitem(ui, t!("Gérer les étiquettes…"), "", true) {
        actions.push(Action::ManageTags);
    }
}

/// Pastille sur l'icône d'un élément copié (Ctrl+C) ou coupé (Ctrl+X)
fn paint_clip_emblem(icons: &Icons, ui: &egui::Ui, icon: Rect, clip: Clipped) {
    let (name, glyph) = match clip {
        Clipped::No => return,
        Clipped::Copied => ("edit-copy-symbolic", "⎘"),
        Clipped::Cut => ("edit-cut-symbolic", "✂"),
    };
    let d = (icon.width() * 0.45).clamp(12.0, 26.0);
    let c = pos2(icon.right() - d * 0.35, icon.bottom() - d * 0.35);
    let v = ui.visuals();
    // Anneau de la couleur du fond pour détacher la pastille de l'icône
    ui.painter().circle_filled(c, d / 2.0 + 1.5, v.panel_fill);
    ui.painter().circle_filled(c, d / 2.0, v.hyperlink_color);
    let r = Rect::from_center_size(c, Vec2::splat(d * 0.62));
    icons.paint_symbolic(ui, r, name, glyph, Color32::WHITE);
}

#[allow(clippy::too_many_arguments)]
fn paint_row(ui: &egui::Ui, rect: Rect, e: &Entry, sel: bool, hovered: bool, show_kind: bool, clip: Clipped, row: &RowText, round: f32) {
    let v = ui.visuals();
    let painter = ui.painter_at(rect);
    let bg = rect.shrink2(Vec2::new(6.0, 1.0));
    if sel {
        painter.rect_filled(bg, round, v.selection.bg_fill);
    } else if hovered {
        painter.rect_filled(bg, round, v.widgets.hovered.weak_bg_fill);
    }
    let color = item_color(if sel { v.selection.stroke.color } else { v.text_color() }, clip, e.hidden && !sel);
    let weak = item_color(if sel { v.selection.stroke.color.gamma_multiply(0.75) } else { v.weak_text_color() }, clip, e.hidden && !sel);
    let cy = rect.center().y;
    let c = Columns::new(rect.left(), rect.right(), show_kind);
    let icon_rect = Rect::from_center_size(pos2(rect.left() + 14.0 + row.icon_size / 2.0, cy), vec2(row.icon_size, row.icon_size));
    row.icons.paint_entry(ui, icon_rect, &e.path, e.kind, row.icon.as_deref(), icon_tint(clip, e.hidden));
    paint_clip_emblem(row.icons, ui, icon_rect, clip);
    paint_tag_dots(ui, icon_rect, &e.tags);
    let name_x = icon_rect.right() + 10.0;
    let name_clip = Rect::from_min_max(pos2(name_x, rect.top()), pos2(c.name_end, rect.bottom()));
    let mut name = e.name.clone();
    if e.is_symlink {
        name.push_str("  ⤴");
    }
    painter
        .with_clip_rect(name_clip)
        .text(pos2(name_x, cy), Align2::LEFT_CENTER, name, FontId::proportional(row.body), color);
    let small = FontId::proportional(row.body * 0.92);
    if show_kind {
        match &row.location {
            // Emplacement coupé à la largeur de la colonne
            Some(loc) => {
                let clip = Rect::from_min_max(pos2(c.kind, rect.top()), pos2(c.size - 8.0, rect.bottom()));
                painter.with_clip_rect(clip).text(pos2(c.kind, cy), Align2::LEFT_CENTER, loc, small.clone(), weak);
            }
            None => {
                painter.text(pos2(c.kind, cy), Align2::LEFT_CENTER, e.kind.label(), small.clone(), weak);
            }
        }
    }
    painter.text(pos2(c.size, cy), Align2::LEFT_CENTER, &row.size, small.clone(), weak);
    painter.text(pos2(c.date, cy), Align2::LEFT_CENTER, &row.date, small, weak);
}

/// Nom sur trois lignes au plus, raccourci au milieu (« Science_Vie_HS_20…et.pdf »)
fn tile_label(ui: &egui::Ui, name: &str, width: f32, font: FontId, color: Color32) -> std::sync::Arc<egui::Galley> {
    use std::cell::RefCell;
    use std::collections::HashMap;
    // Texte raccourci déjà calculé, par nom, largeur et taille de police : la recherche
    // du bon raccourci (plusieurs mises en page) n'est faite qu'une fois par nom
    thread_local! {
        static SHORT: RefCell<HashMap<(String, u32, u32), String>> = RefCell::new(HashMap::new());
    }
    let make = |text: String| {
        let mut job = egui::text::LayoutJob::simple(text, font.clone(), color, width);
        job.halign = Align::Center;
        ui.fonts(|f| f.layout_job(job))
    };
    let key = (name.to_string(), width.round() as u32, (font.size * 10.0) as u32);
    if let Some(t) = SHORT.with(|m| m.borrow().get(&key).cloned()) {
        return make(t);
    }
    let g = make(name.to_string());
    let text = if g.rows.len() <= 3 {
        name.to_string()
    } else {
        // Raccourci au milieu (« Rapport trimes…tre 2.pdf »), recherche par dichotomie
        let chars: Vec<char> = name.chars().collect();
        let tail = 8.min(chars.len() / 2);
        let build = |keep: usize| {
            let head: String = chars[..keep].iter().collect();
            let end: String = chars[chars.len() - tail..].iter().collect();
            format!("{head}…{end}")
        };
        let (mut lo, mut hi) = (1usize, chars.len().saturating_sub(tail).max(1));
        while lo < hi {
            let mid = (lo + hi + 1) / 2;
            if make(build(mid)).rows.len() <= 3 {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        build(lo)
    };
    SHORT.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() > 20_000 {
            m.clear();
        }
        m.insert(key, text.clone());
    });
    if text == name {
        g
    } else {
        make(text)
    }
}

/// Teinte des éléments cachés, comme Nautilus : atténués et tirant sur le gris bleu
const HIDDEN_TINT: Color32 = Color32::from_rgba_premultiplied(140, 154, 176, 180);
const HIDDEN_TEXT: Color32 = Color32::from_rgb(0x7b, 0x8a, 0xa3);

/// Teinte appliquée à l'icône selon l'état de l'élément
fn icon_tint(clip: Clipped, hidden: bool) -> Color32 {
    if clip == Clipped::Cut {
        Color32::from_white_alpha(115)
    } else if hidden {
        HIDDEN_TINT
    } else {
        Color32::WHITE
    }
}

/// Couleur du texte d'un élément : pâle s'il est coupé, gris bleu s'il est caché
fn item_color(c: Color32, clip: Clipped, hidden: bool) -> Color32 {
    let c = if hidden {
        let t = 0.55;
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
        Color32::from_rgb(m(c.r(), HIDDEN_TEXT.r()), m(c.g(), HIDDEN_TEXT.g()), m(c.b(), HIDDEN_TEXT.b()))
    } else {
        c
    };
    if clip == Clipped::Cut {
        c.gamma_multiply(0.45)
    } else {
        c
    }
}

/// Disposition d'une vignette : l'icône, le nom en dessous, et la zone sensible qui
/// les entoure au plus près (le reste de la case reste du vide cliquable)
struct TileLayout {
    hit: Rect,
    icon: Rect,
    label: std::sync::Arc<egui::Galley>,
    label_pos: Pos2,
}

fn tile_layout(ui: &egui::Ui, cell: Rect, name: &str, icon_px: f32, body: f32, color: Color32) -> TileLayout {
    let icon = Rect::from_center_size(pos2(cell.center().x, cell.top() + 8.0 + icon_px / 2.0), vec2(icon_px, icon_px));
    let label = tile_label(ui, name, cell.width() - 12.0, FontId::proportional(body), color);
    let label_pos = pos2(cell.center().x, icon.bottom() + 8.0);
    let size = label.size();
    let text = Rect::from_min_size(pos2(cell.center().x - size.x / 2.0, label_pos.y), size);
    let hit = icon.expand(6.0).union(text.expand2(vec2(8.0, 4.0))).intersect(cell);
    TileLayout { hit, icon, label, label_pos }
}

#[allow(clippy::too_many_arguments)]
fn paint_tile(
    icons: &Icons,
    ui: &egui::Ui,
    lay: &TileLayout,
    e: &Entry,
    sel: bool,
    hovered: bool,
    clip: Clipped,
    icon: Option<String>,
    thumb: Option<&Thumb>,
    round: f32,
) {
    let v = ui.visuals();
    let painter = ui.painter_at(lay.hit.expand(2.0));
    if sel {
        painter.rect_filled(lay.hit, round, v.selection.bg_fill);
    } else if hovered {
        painter.rect_filled(lay.hit, round, v.widgets.hovered.weak_bg_fill);
    }
    let tint = icon_tint(clip, e.hidden);
    let area = lay.icon;

    let mut drawn = false;
    if let Some(t) = thumb {
        let (img, size) = match t {
            Thumb::Uri(u) => {
                let img = egui::Image::new(u.clone());
                match img.load_for_size(ui.ctx(), area.size()) {
                    Ok(egui::load::TexturePoll::Ready { texture }) => (Some(img), texture.size),
                    _ => (None, Vec2::ZERO),
                }
            }
            Thumb::Texture(tex) => (Some(egui::Image::new((tex.id(), tex.size_vec2()))), tex.size_vec2()),
        };
        if let Some(img) = img {
            if size.x > 0.0 && size.y > 0.0 {
                let scale = (area.width() / size.x).min(area.height() / size.y);
                let r = Rect::from_center_size(area.center(), size * scale);
                img.tint(tint).paint_at(ui, r);
                // Fin cadre autour des pages, comme les miniatures de Nautilus
                if e.kind != FileKind::Image {
                    painter.rect_stroke(r, 1.0, egui::Stroke::new(1.0_f32, Color32::from_black_alpha(50)));
                }
                drawn = true;
            }
        }
    }
    if !drawn {
        icons.paint_entry(ui, area, &e.path, e.kind, icon.as_deref(), tint);
    }
    paint_clip_emblem(icons, ui, area.shrink(area.width() * 0.06), clip);
    paint_tag_dots(ui, area.shrink(area.width() * 0.06), &e.tags);
    // Couleurs déjà fixées dans la mise en page du nom (tile_layout)
    painter.galley(lay.label_pos, lay.label.clone(), v.text_color());
}

/// Ligne de menu à la manière de GNOME : libellé à gauche, raccourci grisé à droite.
fn mitem(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool) -> bool {
    let clicked = mrow(ui, label, shortcut, enabled, 0.0);
    if clicked {
        ui.close_menu();
    }
    clicked
}

/// Ligne de menu sans fermeture du menu ; `indent` décale le texte (sous-liste)
fn mrow(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool, indent: f32) -> bool {
    let body = body_size(ui);
    let w = ui.available_width().max(280.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, (body * 2.3).max(34.0)), if enabled { Sense::click() } else { Sense::hover() });
    let v = ui.visuals();
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, v.widgets.hovered.weak_bg_fill);
    }
    let color = if enabled { v.text_color() } else { v.weak_text_color().gamma_multiply(0.6) };
    let weak = v.weak_text_color().gamma_multiply(if enabled { 1.0 } else { 0.6 });
    let cy = rect.center().y;
    ui.painter().text(pos2(rect.left() + 12.0 + indent, cy), Align2::LEFT_CENTER, label, FontId::proportional(body), color);
    if !shortcut.is_empty() {
        ui.painter().text(pos2(rect.right() - 12.0, cy), Align2::RIGHT_CENTER, shortcut, FontId::proportional(body * 0.95), weak);
    }
    enabled && resp.clicked()
}

fn msep(ui: &mut egui::Ui) {
    ui.add_space(3.0);
    ui.separator();
    ui.add_space(3.0);
}

/// Réglages communs aux menus contextuels
fn menu_style(ui: &mut egui::Ui) {
    ui.set_min_width(300.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.spacing_mut().button_padding = vec2(12.0, 8.0);
}

/// « Nouveau document » : un clic déplie la liste des types dans le menu même, juste
/// en dessous. Un sous-menu séparé se plaçait par-dessus le menu près du bord droit de
/// l'écran et cachait les commandes suivantes. Le menu se souvient s'il était déplié.
fn new_document_items(ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let id = egui::Id::new("menu_nouveau_document_deplie");
    let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if mrow(ui, t!("Nouveau document"), if open { "⌄" } else { "›" }, true, 0.0) {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
    if !open {
        return;
    }
    for k in NewKind::ALL {
        if k != NewKind::Folder && mrow(ui, k.label(), "", true, 20.0) {
            actions.push(Action::NewFile(k));
            ui.close_menu();
        }
    }
    ui.add_space(2.0);
}

/// Ce que le menu d'un élément doit savoir
struct MenuInfo<'a> {
    in_trash: bool,
    delete_now: bool,
    starred: bool,
    /// Nombre d'éléments concernés (sélection multiple)
    count: usize,
    open: Option<&'a apps::OpenWith>,
    terminal: Option<&'a str>,
    /// Serveur enregistré (vue Réseau)
    saved_server: bool,
    /// Disques SharePoint (vue Réseau seulement, sinon vide)
    sharepoint: &'a [sharepoint::Drive],
    /// Vue étiquette, recherche, Récents ou Favoris : l'élément est ailleurs
    special: bool,
}

fn item_menu(ui: &mut egui::Ui, e: &Entry, m: &MenuInfo, actions: &mut Vec<Action>) {
    // Disque SharePoint de la vue Réseau, monté (son dossier) ou non (sharepoint://)
    if let Some(d) = m.sharepoint.iter().find(|d| e.path == d.mount_point || e.path == d.uri()) {
        sharepoint_ui::drive_menu(ui, d, e.path == d.mount_point, actions);
        return;
    }
    menu_style(ui);
    // Ordinateur découvert sur le réseau : seulement se connecter
    if e.path.to_string_lossy().contains("://") {
        let uri = e.path.to_string_lossy().into_owned();
        if mitem(ui, t!("Se connecter"), t!("Entrée"), true) {
            actions.push(Action::Open(e.path.clone()));
        }
        let label = if m.saved_server { t!("Modifier la connexion…") } else { t!("Se connecter avec des identifiants…") };
        if mitem(ui, label, "", true) {
            actions.push(Action::Connect(Some(uri.clone())));
        }
        if m.saved_server {
            msep(ui);
            if mitem(ui, t!("Retirer de la liste"), "", true) {
                actions.push(Action::ForgetServer(uri));
            }
        }
        return;
    }
    let p = e.path.clone();
    let single = m.count <= 1;
    let mount_root = network::gvfs_root().map(|r| e.path.parent() == Some(r.as_path())).unwrap_or(false);

    if m.in_trash {
        if mitem(ui, t!("Restaurer depuis la corbeille"), "", true) {
            actions.push(Action::Restore(p.clone()));
        }
        msep(ui);
        if mitem(ui, t!("Supprimer définitivement"), t!("Suppr"), true) {
            actions.push(Action::Trash(p.clone()));
        }
        msep(ui);
        if mitem(ui, t!("Propriétés"), t!("Alt+Entrée"), single) {
            actions.push(Action::Properties(p));
        }
        return;
    }

    if e.is_dir {
        if mitem(ui, t!("Ouvrir"), t!("Entrée"), single) {
            actions.push(Action::Open(p.clone()));
        }
        if mitem(ui, t!("Ouvrir dans un nouvel onglet"), "", single) {
            actions.push(Action::NewTab(p.clone()));
        }
        if mitem(ui, t!("Ouvrir dans une nouvelle fenêtre"), "", single) {
            actions.push(Action::NewWindow(p.clone()));
        }
        if let Some(t) = m.terminal {
            if mitem(ui, &tf!("Ouvrir dans {}", t), "", single) {
                actions.push(Action::OpenTerminal(p.clone()));
            }
        }
    } else {
        let label = match m.open.and_then(|o| o.default.as_ref()) {
            Some(app) => tf!("Ouvrir avec {}", app.name),
            None => t!("Ouvrir").to_string(),
        };
        if mitem(ui, &label, t!("Entrée"), true) {
            actions.push(Action::OpenSelection(p.clone()));
        }
        if cfg!(not(target_os = "macos")) && mitem(ui, t!("Ouvrir avec une autre application"), "", true) {
            actions.push(Action::OpenWithDialog(p.clone()));
        }
        // Fichier texte : l'éditeur d'Arbora, quel que soit le réglage du double clic
        if single && editor_ui::editable(&p) && mitem(ui, t!("Modifier dans Arbora"), "", true) {
            actions.push(Action::EditText(p.clone()));
        }
    }
    // Étiquettes et favoris en haut du menu : un menu plus haut que l'écran est
    // coupé en bas, et ces commandes servent souvent
    msep(ui);
    if m.special && mitem(ui, t!("Ouvrir l'emplacement"), "", true) {
        actions.push(Action::OpenLocation(p.clone()));
    }
    if mitem(ui, t!("Étiquettes…"), "", true) {
        actions.push(Action::EditTags(p.clone()));
    }
    if mitem(ui, t!("Suggérer des étiquettes…"), "", true) {
        actions.push(Action::SuggestTags(p.clone()));
    }
    if !e.is_dir && e.name.starts_with(tags::EXPORT_PREFIX) && e.name.ends_with(".txt") && mitem(ui, t!("Importer ces étiquettes"), "", true) {
        actions.push(Action::ImportTags(p.clone()));
    }
    let star = if m.starred { t!("Retirer des favoris") } else { t!("Ajouter aux favoris") };
    if mitem(ui, star, "", true) {
        actions.push(Action::ToggleStar(p.clone()));
    }
    msep(ui);
    if mitem(ui, t!("Couper"), t!("Ctrl+X"), true) {
        actions.push(Action::Cut(p.clone()));
    }
    if mitem(ui, t!("Copier"), t!("Ctrl+C"), true) {
        actions.push(Action::Copy(p.clone()));
    }
    if mitem(ui, t!("Déplacer vers…"), "", true) {
        actions.push(Action::MoveTo(p.clone()));
    }
    if mitem(ui, t!("Copier vers…"), "", true) {
        actions.push(Action::CopyTo(p.clone()));
    }
    if mitem(ui, t!("Dupliquer"), "", true) {
        actions.push(Action::Duplicate(p.clone()));
    }
    msep(ui);
    if mitem(ui, t!("Renommer…"), "F2", single) {
        actions.push(Action::StartRename(p.clone()));
    }
    // Archive : propositions d'extraction
    if single && !e.is_dir && archive::kind(&p).is_some() {
        let base = archive::base_name(&p);
        if mitem(ui, t!("Extraire ici"), "", true) {
            actions.push(Action::Extract(p.clone(), archive::Into_::Smart, None));
        }
        if mitem(ui, &tf!("Extraire dans « {} »", short_middle(&base, 28)), "", true) {
            actions.push(Action::Extract(p.clone(), archive::Into_::Folder, None));
        }
        if mitem(ui, t!("Extraire vers…"), "", true) {
            actions.push(Action::ExtractTo(p.clone()));
        }
    }
    // Propositions de compression, avec le nom déjà choisi. Dépliées dans le menu
    // même, comme « Nouveau document » : un sous-menu s'ouvrait au survol par-dessus
    // les commandes suivantes (Étiquettes, Favoris…) et empêchait de les atteindre.
    let id = egui::Id::new("menu_compresser_deplie");
    let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if mrow(ui, t!("Compresser"), if open { "⌄" } else { "›" }, true, 0.0) {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
    if open {
        let name = if m.count > 1 { t!("Archive").to_string() } else { archive::default_name(std::slice::from_ref(&p)) };
        for f in formats() {
            let label = format!("{}{}", short_middle(&name, 28), f.ext());
            if mrow(ui, &label, "", true, 20.0) {
                actions.push(Action::CompressAs(p.clone(), *f));
                ui.close_menu();
            }
        }
        if mrow(ui, t!("Autre nom ou format…"), "", true, 20.0) {
            actions.push(Action::Compress(p.clone()));
            ui.close_menu();
        }
        ui.add_space(2.0);
    }
    if e.is_dir && single && mitem(ui, t!("Ajouter aux signets"), t!("Ctrl+D"), true) {
        actions.push(Action::AddBookmark(p.clone()));
    }
    msep(ui);
    if mount_root && mitem(ui, t!("Déconnecter"), "", true) {
        actions.push(Action::Unmount(p.clone()));
    }
    if mitem(ui, t!("Mettre à la corbeille"), t!("Suppr"), true) {
        actions.push(Action::Trash(p.clone()));
    }
    if m.delete_now && mitem(ui, t!("Supprimer définitivement"), t!("Maj+Suppr"), true) {
        actions.push(Action::DeleteNow(p.clone()));
    }
    msep(ui);
    if mitem(ui, t!("Propriétés"), t!("Alt+Entrée"), single) {
        actions.push(Action::Properties(p));
    }
}

/// Clic droit dans le vide d'un dossier, comme dans Nautilus
fn background_menu(
    ui: &mut egui::Ui,
    current: &Path,
    can_paste: bool,
    no_create: bool,
    terminal: Option<&str>,
    actions: &mut Vec<Action>,
) {
    menu_style(ui);
    if !no_create {
        if mitem(ui, t!("Nouveau dossier…"), t!("Maj+Ctrl+N"), true) {
            actions.push(Action::NewFile(NewKind::Folder));
        }
        new_document_items(ui, actions);
    }
    if cfg!(not(target_os = "macos")) && mitem(ui, t!("Ouvrir avec…"), "", true) {
        actions.push(Action::OpenWithDialog(current.to_path_buf()));
    }
    msep(ui);
    if mitem(ui, t!("Coller"), t!("Ctrl+V"), can_paste) {
        actions.push(Action::Paste);
    }
    if mitem(ui, t!("Tout sélectionner"), t!("Ctrl+A"), true) {
        actions.push(Action::SelectAll);
    }
    if !no_create && mitem(ui, t!("Suggérer des étiquettes pour ce dossier…"), "", true) {
        actions.push(Action::SuggestTags(current.to_path_buf()));
    }
    if let Some(t) = terminal {
        msep(ui);
        if mitem(ui, &tf!("Ouvrir dans {}", t), "", true) {
            actions.push(Action::OpenTerminal(current.to_path_buf()));
        }
    }
    msep(ui);
    if mitem(ui, t!("Propriétés"), t!("Alt+Entrée"), true) {
        actions.push(Action::Properties(current.to_path_buf()));
    }
}

/// Entrée de la barre latérale. `group` sépare emplacements, signets et disques.
pub struct SideItem {
    icon: String,
    fallback: &'static str,
    label: String,
    path: PathBuf,
    group: u8,
    /// Disque SharePoint (label = nom du disque)
    sharepoint: bool,
    /// Coffre Cryptomator ouvert (path = dossier déchiffré)
    vault: bool,
}

fn recent_path() -> PathBuf {
    PathBuf::from("recent:///")
}

fn starred_path() -> PathBuf {
    PathBuf::from("starred:///")
}

fn network_path() -> PathBuf {
    PathBuf::from("network:///")
}

/// Disposition d'une vue virtualisée (liste : une colonne ; grille : plusieurs).
/// Permet de calculer la place de n'importe quel élément sans le créer.
#[derive(Clone, Copy)]
struct Geom {
    /// Coin du premier élément, en coordonnées de l'écran (suit le défilement)
    origin: Pos2,
    /// Écart d'un élément au suivant (x : colonne, y : rangée)
    step: Vec2,
    cell: Vec2,
    cols: usize,
    /// Marge retirée de chaque case pour le lasso (vide de part et d'autre de l'icône)
    inset: Vec2,
}

impl Geom {
    fn rect(&self, k: usize) -> Rect {
        let (row, col) = (k / self.cols, k % self.cols);
        Rect::from_min_size(self.origin + vec2(col as f32 * self.step.x, row as f32 * self.step.y), self.cell)
    }

    /// Éléments des rangées qui touchent `area`
    fn range(&self, area: Rect, n: usize) -> std::ops::Range<usize> {
        let first = ((area.top() - self.origin.y) / self.step.y).floor().max(0.0) as usize;
        let last = ((area.bottom() - self.origin.y) / self.step.y).ceil().max(0.0) as usize + 1;
        (first * self.cols).min(n)..(last * self.cols).min(n)
    }
}

/// Défilement automatique quand le pointeur approche du haut ou du bas pendant
/// un lasso ou un glisser-déposer
fn edge_scroll(ui: &mut egui::Ui, clip: Rect) {
    let Some(pos) = ui.input(|i| i.pointer.hover_pos()) else { return };
    if !ui.input(|i| i.pointer.any_down()) || pos.x < clip.left() || pos.x > clip.right() {
        return;
    }
    let edge = 32.0;
    let dy = if pos.y > clip.bottom() - edge {
        -(pos.y - (clip.bottom() - edge)).min(edge) * 0.6
    } else if pos.y < clip.top() + edge {
        ((clip.top() + edge) - pos.y).min(edge) * 0.6
    } else {
        0.0
    };
    if dy != 0.0 {
        ui.scroll_with_delta(vec2(0.0, dy));
        ui.ctx().request_repaint();
    }
}

/// Même disque : glisser déplace. Disque différent : glisser copie (comme Nautilus).
fn same_device(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::symlink_metadata(a), fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev(),
            _ => true,
        }
    }
    #[cfg(not(unix))]
    {
        let root = |p: &Path| p.components().next().map(|c| c.as_os_str().to_ascii_lowercase());
        root(a) == root(b)
    }
}

/// Dossier sous le pointeur pendant un glisser-déposer interne
fn is_drop_target(ui: &egui::Ui, rect: Rect, e: &Entry, dragged: Option<&Vec<PathBuf>>) -> bool {
    match dragged {
        Some(d) => e.is_dir && !d.contains(&e.path) && !e.path.to_string_lossy().contains("://") && ui.rect_contains_pointer(rect),
        None => false,
    }
}

fn paint_drop(ui: &egui::Ui, rect: Rect) {
    let c = ui.visuals().selection.bg_fill;
    ui.painter().rect_stroke(rect, 6.0, egui::Stroke::new(2.0_f32, c));
}

/// Titre d'onglet : nom du dossier, ou nom de l'emplacement spécial
fn tab_title(p: &Path) -> String {
    if search::is_search_path(p) {
        return t!("Recherche").into();
    }
    if let Some(name) = tags::tag_of_path(p) {
        return name;
    }
    if *p == recent_path() {
        return t!("Récents").into();
    }
    if *p == starred_path() {
        return t!("Favoris").into();
    }
    if *p == network_path() {
        return t!("Réseau").into();
    }
    if fs_ops::trash_files_dir().map_or(false, |t| p == t) {
        return t!("Corbeille").into();
    }
    if dirs::home_dir().map_or(false, |h| p == h) {
        return t!("Dossier personnel").into();
    }
    match p.file_name() {
        Some(n) => n.to_string_lossy().into_owned(),
        None => p.display().to_string(),
    }
}

/// Fenêtre de choix du dossier : se placer dans `dir` et lister ses sous-dossiers
fn pick_go(d: &mut PickDialog, dir: PathBuf) {
    let mut subs: Vec<PathBuf> = fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false) || e.path().is_dir())
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    subs.sort_by_key(|p| name_of(p).to_lowercase());
    d.path_text = dir.display().to_string();
    d.dir = dir;
    d.subdirs = subs;
}

/// Crans de taille des icônes de la grille (pixels logiques). Des crans plutôt qu'une
/// taille libre : chaque taille d'icône est dessinée une fois puis gardée en mémoire,
/// une taille libre en créerait une à chaque pas du geste.
const GRID_ZOOM: [f32; 10] = [32.0, 40.0, 48.0, 64.0, 80.0, 96.0, 128.0, 160.0, 192.0, 256.0];

/// Cran le plus proche d'une taille d'icône
fn zoom_index(px: f32) -> usize {
    GRID_ZOOM
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - px).abs().total_cmp(&(b.1 - px).abs()))
        .map_or(3, |(i, _)| i)
}

/// Tri par défaut de GNOME Fichiers (réglages default-sort-order et
/// default-sort-in-reverse-order)
fn nautilus_sort(g: &gnome::GnomeSettings) -> SortChain {
    let by = match g.sort.as_str() {
        "size" => SortBy::Size,
        "type" => SortBy::Kind,
        "mtime" | "atime" => SortBy::Modified,
        _ => SortBy::Name,
    };
    let mut c = SortChain::single(by);
    if g.sort_reverse {
        c.toggle(0);
    }
    c
}

/// Tri commun à la vue et aux colonnes : dossiers d'abord si demandé, puis les
/// critères dans l'ordre
fn sort_list(v: &mut [Entry], chain: &SortChain, dirs_first: bool) {
    // Dossiers d'abord (ou toujours par nom, voir sorting::compare_items)
    v.sort_unstable_by(|a, b| crate::sorting::compare_items(chain, a, b, dirs_first));
}

/// Vue au démarrage : colonnes si choisies dans Arbora, sinon grille ou liste
/// (réglage commun avec Nautilus)
fn default_view(s: &Settings, grid: bool) -> ViewMode {
    if s.columns_view {
        ViewMode::Columns
    } else if grid {
        ViewMode::Grid
    } else {
        ViewMode::List
    }
}

/// Un dossier caché entre `root` et `p` (exclus) ?
fn hidden_between(root: &Path, p: &Path) -> bool {
    p.strip_prefix(root)
        .map(|rest| rest.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')))
        .unwrap_or(false)
}

/// Première colonne pour le dossier `p` : le dossier personnel si `p` s'y trouve
/// (sans passer par un dossier caché non affiché), sinon `p` lui-même
fn column_root(p: &Path, show_hidden: bool, special: bool) -> PathBuf {
    if !special {
        if let Some(home) = dirs::home_dir() {
            if p.starts_with(&home) && (show_hidden || !hidden_between(&home, p)) {
                return home;
            }
        }
    }
    p.to_path_buf()
}

/// Dossiers des colonnes, de `root` à `current` compris
fn column_dirs(root: &Path, current: &Path) -> Vec<PathBuf> {
    let Ok(rest) = current.strip_prefix(root) else {
        return vec![current.to_path_buf()];
    };
    let mut dirs = vec![root.to_path_buf()];
    let mut p = root.to_path_buf();
    for c in rest.components() {
        p.push(c);
        dirs.push(p.clone());
    }
    dirs
}

/// Surlignage d'une ligne de la vue en colonnes
#[derive(Clone, Copy, PartialEq, Eq)]
enum ColMark {
    None,
    /// Dossier ouvert dans la colonne suivante (sélection inactive, comme le Finder)
    Path,
    /// Élément sélectionné dans la dernière colonne
    Selected,
}

/// Réglages de dessin communs à toutes les lignes d'une colonne
struct ColRow<'a> {
    icons: &'a Icons,
    icon: Option<&'a str>,
    icon_size: f32,
    body: f32,
    round: f32,
}

/// Ligne compacte de la vue en colonnes : icône, nom raccourci par « … », chevron
/// pour les dossiers
fn paint_col_row(ui: &egui::Ui, rect: Rect, e: &Entry, mark: ColMark, hovered: bool, clip: Clipped, look: &ColRow) {
    let v = ui.visuals();
    let painter = ui.painter_at(rect);
    let bg = rect.shrink2(Vec2::new(4.0, 1.0));
    let fill = match mark {
        ColMark::Selected => Some(v.selection.bg_fill),
        ColMark::Path => Some(v.selection.bg_fill.gamma_multiply(0.3)),
        ColMark::None if hovered => Some(v.widgets.hovered.weak_bg_fill),
        ColMark::None => None,
    };
    if let Some(c) = fill {
        painter.rect_filled(bg, look.round, c);
    }
    let sel = mark == ColMark::Selected;
    let color = item_color(if sel { v.selection.stroke.color } else { v.text_color() }, clip, e.hidden && !sel);
    let cy = rect.center().y;
    let icon_rect = Rect::from_center_size(pos2(rect.left() + 12.0 + look.icon_size / 2.0, cy), Vec2::splat(look.icon_size));
    look.icons.paint_entry(ui, icon_rect, &e.path, e.kind, look.icon, icon_tint(clip, e.hidden));
    paint_clip_emblem(look.icons, ui, icon_rect, clip);
    paint_tag_dots(ui, icon_rect, &e.tags);
    let x = icon_rect.right() + 8.0;
    let right = if e.is_dir { rect.right() - 24.0 } else { rect.right() - 8.0 };
    // Une seule ligne, coupée par « … » : la mise en page est mise en cache par egui
    let mut job = egui::text::LayoutJob::single_section(e.name.clone(), egui::TextFormat::simple(FontId::proportional(look.body), color));
    job.wrap = egui::text::TextWrapping {
        max_width: (right - x).max(10.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = ui.fonts(|f| f.layout_job(job));
    painter.galley(pos2(x, cy - galley.size().y / 2.0), galley, color);
    if e.is_dir {
        let weak = if sel { v.selection.stroke.color } else { v.weak_text_color() };
        painter.text(pos2(rect.right() - 12.0, cy), Align2::CENTER_CENTER, "›", FontId::proportional(look.body * 1.3), weak);
    }
}

/// Clics de la vue en colonnes. Un dossier s'ouvre dès le premier clic dans la
/// colonne suivante, comme dans le Finder. Un fichier d'une colonne de gauche fait de
/// cette colonne la dernière, puis il y est sélectionné.
fn column_clicks(resp: &egui::Response, e: &Entry, dir: &Path, is_last: bool, single_click: bool, actions: &mut Vec<Action>) {
    let m = resp.ctx.input(|i| i.modifiers);
    let plain = !m.command && !m.shift;
    if resp.clicked() {
        if is_last && !plain {
            actions.push(Action::Click(e.path.clone(), m.command, m.shift));
        } else if e.is_dir {
            actions.push(Action::Open(e.path.clone()));
        } else if is_last {
            actions.push(Action::Click(e.path.clone(), false, false));
            if single_click {
                actions.push(Action::Open(e.path.clone()));
            }
        } else {
            actions.push(Action::ColumnSelect(dir.to_path_buf(), e.path.clone()));
        }
    }
    if resp.secondary_clicked() {
        actions.push(if is_last { Action::Context(e.path.clone()) } else { Action::ColumnSelect(dir.to_path_buf(), e.path.clone()) });
    }
    if resp.middle_clicked() && e.is_dir {
        actions.push(Action::NewTab(e.path.clone()));
    }
    // Glisser depuis la dernière colonne seulement : la sélection multiple y vit
    if is_last && resp.drag_started_by(egui::PointerButton::Primary) {
        actions.push(Action::StartDrag(e.path.clone()));
    }
    if plain && !e.is_dir && !single_click && resp.double_clicked() {
        actions.push(Action::Open(e.path.clone()));
    }
}

fn matches_virtual(p: &Path) -> bool {
    p == recent_path() || p == starred_path() || p == network_path() || tags::is_tag_path(p) || search::is_search_path(p)
}

fn server_id() -> egui::Id {
    egui::Id::new("adresse_serveur")
}

fn bookmarks_file() -> Option<PathBuf> {
    desktop::config_home().map(|c| c.join("gtk-3.0/bookmarks"))
}

/// Signets GTK partagés avec Nautilus ; à défaut, les dossiers personnels habituels.
fn bookmarks() -> Vec<(PathBuf, String)> {
    let from_file = bookmarks_file()
        .and_then(|f| fs::read_to_string(f).ok())
        .map(|t| gnome::parse_bookmarks(&t))
        .unwrap_or_default();
    if !from_file.is_empty() {
        return from_file;
    }
    [
        (dirs::desktop_dir(), t!("Bureau")),
        (dirs::document_dir(), t!("Documents")),
        (dirs::download_dir(), t!("Téléchargements")),
        (dirs::audio_dir(), t!("Musique")),
        (dirs::picture_dir(), t!("Images")),
        (dirs::video_dir(), t!("Vidéos")),
    ]
    .into_iter()
    .filter_map(|(p, n)| p.map(|p| (p, n.to_string())))
    .collect()
}

fn add_bookmark(path: &Path) -> std::io::Result<()> {
    let file = bookmarks_file().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "configuration"))?;
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut text = fs::read_to_string(&file).unwrap_or_default();
    let line = crate::thumbcache::file_uri(path);
    if text.lines().any(|l| l.split(' ').next() == Some(line.as_str())) {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&line);
    text.push('\n');
    fs::write(file, text)
}

/// « Date ↓ 2 » : critère, sens et rang dans la chaîne (si plusieurs critères)
fn sort_label(s: SortBy, pos: Option<(usize, bool)>, n: usize) -> String {
    sort_label_short(s.label(), pos, n)
}

fn sort_label_short(label: &str, pos: Option<(usize, bool)>, n: usize) -> String {
    match pos {
        None => label.to_string(),
        Some((rank, asc)) => {
            let arrow = if asc { "▲" } else { "▼" };
            if n > 1 {
                format!("{label} {arrow}{rank}")
            } else {
                format!("{label} {arrow}")
            }
        }
    }
}

/// Couleurs des emplacements de la barre latérale sous Windows 11 (comme l'Explorateur)
fn win_place_color(icon: &str) -> Option<Color32> {
    let c = |r, g, b| Some(Color32::from_rgb(r, g, b));
    match icon {
        "user-home-symbolic" => c(0xd9, 0x8c, 0x1f),
        "user-desktop-symbolic" => c(0x1c, 0x86, 0xd8),
        "folder-documents-symbolic" => c(0x4a, 0x6f, 0xa5),
        "folder-download-symbolic" => c(0x1d, 0x9a, 0x4a),
        "folder-music-symbolic" => c(0xe0, 0x5a, 0x1c),
        "folder-pictures-symbolic" => c(0x1f, 0x7a, 0xe0),
        "folder-videos-symbolic" => c(0x8a, 0x4f, 0xe0),
        "starred-symbolic" => c(0xe8, 0xb0, 0x0f),
        "user-trash-symbolic" => c(0x6e, 0x75, 0x7e),
        "folder-symbolic" => c(0xe3, 0xa0, 0x30),
        _ => None,
    }
}

/// Menu du clic droit sur un emplacement de la barre latérale, comme dans Nautilus
fn side_menu(ui: &mut egui::Ui, item: &SideItem, actions: &mut Vec<Action>) {
    menu_style(ui);
    let p = &item.path;
    let trash = fs_ops::trash_files_dir().map_or(false, |t| *p == t);
    if mitem(ui, t!("Ouvrir"), "", true) {
        actions.push(Action::Navigate(p.clone()));
    }
    if mitem(ui, t!("Ouvrir dans un nouvel onglet"), "", true) {
        actions.push(Action::NewTab(p.clone()));
    }
    if mitem(ui, t!("Ouvrir dans une nouvelle fenêtre"), "", true) {
        actions.push(Action::NewWindow(p.clone()));
    }
    if matches_virtual(p) {
        // Récents, Favoris, Réseau : pas de propriétés
        return;
    }
    if item.vault {
        msep(ui);
        if mitem(ui, t!("Verrouiller le coffre"), "", true) {
            actions.push(Action::CmLock(p.clone()));
        }
        return;
    }
    if item.sharepoint {
        msep(ui);
        if sharepoint::is_mounted(p) {
            if mitem(ui, t!("Démonter"), "", true) {
                actions.push(Action::SpUnmount(item.label.clone()));
            }
        } else if mitem(ui, t!("Monter"), "", true) {
            actions.push(Action::SpMount(item.label.clone()));
        }
        if mitem(ui, t!("Modifier…"), "", true) {
            actions.push(Action::SpEdit(item.label.clone()));
        }
        return;
    }
    if trash {
        if trash_settings_available() {
            msep(ui);
            if mitem(ui, t!("Paramètres de la corbeille"), "", true) {
                actions.push(Action::TrashSettings);
            }
        }
        msep(ui);
        let empty = fs::read_dir(p).map(|mut d| d.next().is_none()).unwrap_or(true);
        if mitem(ui, t!("Vider la corbeille…"), "", !empty) {
            actions.push(Action::EmptyTrash);
        }
    } else if item.group == 1 {
        // Signets
        msep(ui);
        if mitem(ui, t!("Retirer des signets"), "", true) {
            actions.push(Action::RemoveBookmark(p.clone()));
        }
        if mitem(ui, t!("Renommer"), "", true) {
            actions.push(Action::RenameBookmark(p.clone(), item.label.clone()));
        }
    } else if item.group == 2 && network::gvfs_root().map_or(false, |g| p.starts_with(g)) {
        msep(ui);
        if mitem(ui, t!("Déconnecter"), "", true) {
            actions.push(Action::Unmount(p.clone()));
        }
    }
    msep(ui);
    if mitem(ui, t!("Propriétés"), "", true) {
        actions.push(Action::Properties(p.clone()));
    }
}

/// « Paramètres de la corbeille » ouvre les Paramètres de GNOME (Confidentialité)
fn trash_settings_available() -> bool {
    static OK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OK.get_or_init(|| {
        cfg!(target_os = "linux")
            && std::env::var_os("PATH").map_or(false, |path| {
                std::env::split_paths(&path).any(|d| d.join("gnome-control-center").is_file())
            })
    })
}

/// Identifiant enregistré dans les préférences pour un terminal détecté (« ghostty »)
fn terminal_id(t: &apps::Terminal) -> String {
    apps::terminal_ids().into_iter().find(|(_, name)| *name == t.name).map(|(id, _)| id.to_string()).unwrap_or_default()
}

/// Lance une autre fenêtre d'Arbora sur `dir`. Dans une AppImage, on relance
/// le fichier .AppImage lui-même : le programme monté disparaît avec la première fenêtre.
fn spawn_window(dir: &Path) -> std::io::Result<()> {
    let exe = std::env::var_os("APPIMAGE").map(PathBuf::from).map_or_else(std::env::current_exe, Ok)?;
    std::process::Command::new(exe).arg(dir).spawn().map(|_| ())
}

/// Écrit le fichier des signets après modification (retrait ou nouveau nom)
fn edit_bookmarks(path: &Path, label: Option<&str>) -> std::io::Result<()> {
    let file = bookmarks_file().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "configuration"))?;
    let mut text = fs::read_to_string(&file).unwrap_or_default();
    if gnome::parse_bookmarks(&text).is_empty() {
        // Pas encore de fichier : on part des dossiers affichés par défaut
        text = bookmarks()
            .iter()
            .map(|(p, l)| format!("{} {l}\n", crate::thumbcache::file_uri(p)))
            .collect();
    }
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(file, gnome::edit_bookmark(&text, path, label))
}

fn side_items(with_recent: bool, with_network: bool, sp: Vec<(String, PathBuf)>, vaults: Vec<(String, PathBuf)>) -> Vec<SideItem> {
    let mut v: Vec<SideItem> = Vec::new();
    let mut push = |icon: String, fallback: &'static str, label: &str, p: Option<PathBuf>, group: u8| {
        if let Some(p) = p {
            if (p.is_dir() || matches_virtual(&p)) && !v.iter().any(|i| i.path == p && i.group == group) {
                v.push(SideItem { icon, fallback, label: label.to_string(), path: p, group, sharepoint: false, vault: false });
            }
        }
    };
    push("user-home-symbolic".into(), "🏠", t!("Dossier personnel"), dirs::home_dir(), 0);
    if with_recent && cfg!(target_os = "linux") {
        push("document-open-recent-symbolic".into(), "🕘", t!("Récents"), Some(recent_path()), 0);
    }
    push("starred-symbolic".into(), "⭐", t!("Favoris"), Some(starred_path()), 0);
    if with_network {
        push("network-workgroup-symbolic".into(), "🖧", t!("Réseau"), Some(network_path()), 0);
    }
    push("user-trash-symbolic".into(), "🗑", t!("Corbeille"), fs_ops::trash_files_dir(), 0);

    for (path, label) in bookmarks() {
        let icon = crate::icons::special_folder(&path)
            .map(|n| format!("{n}-symbolic"))
            .unwrap_or_else(|| "folder-symbolic".into());
        push(icon, "📁", &label, Some(path), 1);
    }
    for (label, path, removable) in fs_ops::drives() {
        let icon = if removable { "drive-removable-media-symbolic" } else { "drive-harddisk-symbolic" };
        push(icon.into(), "💽", &label, Some(path), 2);
    }
    // Windows : dossiers synchronisés (kDrive, OneDrive…) du volet de l'Explorateur
    for (label, path) in crate::cloudsync::folders() {
        push("folder-remote-symbolic".into(), "☁", &label, Some(path), 2);
    }
    // Partages réseau connectés (les mêmes que dans Nautilus)
    for (label, path) in network::mounted() {
        push("folder-remote-symbolic".into(), "🖧", &label, Some(path), 2);
    }
    // Disques SharePoint, montés ou non : un clic monte le disque puis l'ouvre
    for (name, path) in sp {
        v.push(SideItem { icon: "folder-remote-symbolic".into(), fallback: "☁", label: name, path, group: 2, sharepoint: true, vault: false });
    }
    // Coffres Cryptomator ouverts : un clic ouvre le contenu, le cadenas les verrouille
    for (name, path) in vaults {
        v.push(SideItem { icon: "changes-allow-symbolic".into(), fallback: "🔓", label: name, path, group: 2, sharepoint: false, vault: true });
    }
    v
}

fn path_bar(
    ui: &mut egui::Ui,
    path_edit: &mut Option<String>,
    focus: &mut bool,
    crumbs: Vec<(String, PathBuf)>,
    actions: &mut Vec<Action>,
    icons: &Icons,
    max_right: f32,
) {
    if let Some(text) = path_edit {
        let r = ui.add(
            egui::TextEdit::singleline(text)
                .id(egui::Id::new("saisie_chemin"))
                .frame(false)
                .desired_width((max_right - ui.cursor().left()).max(80.0)),
        );
        if *focus {
            r.request_focus();
            *focus = false;
        }
        if r.lost_focus() {
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                actions.push(Action::Navigate(expand_tilde(text.trim())));
            }
            *path_edit = None;
        }
        return;
    }

    let n = crumbs.len();
    // Chemin très long : on garde le début et les 3 derniers éléments
    let skip_from = if n > 5 { 1 } else { n };
    let skip_to = if n > 5 { n - 3 } else { n };
    let weak = ui.visuals().weak_text_color();
    for (i, (label, path)) in crumbs.into_iter().enumerate() {
        if i >= skip_from && i < skip_to {
            if i == skip_from {
                ui.label(RichText::new("/  …").color(weak));
            }
            continue;
        }
        if i > 0 {
            ui.label(RichText::new("/").color(weak));
        }
        let last = i == n - 1;
        let rt = if last { RichText::new(label.as_str()).strong() } else { RichText::new(label.as_str()).color(weak) };
        let resp = if i == 0 {
            // Les libellés sont traduits : on compare avec la traduction
            let l = label.as_str();
            let name = if tags::is_tag_path(&path) {
                "tag-symbolic"
            } else if search::is_search_path(&path) {
                "edit-find-symbolic"
            } else if l == "Dossier personnel" {
                "user-home-symbolic"
            } else if l == "Corbeille" {
                "user-trash-symbolic"
            } else if l == "Récents" {
                "document-open-recent-symbolic"
            } else if l == "Favoris" {
                "starred-symbolic"
            } else if l == "Réseau" {
                "network-workgroup-symbolic"
            } else {
                "drive-harddisk-symbolic"
            };
            let color = if last { ui.visuals().strong_text_color() } else { weak };
            match icons.symbolic(ui.ctx(), name, color, 16.0) {
                Some(img) => ui.add(egui::Button::image_and_text(img, rt).frame(false)),
                None => ui.add(egui::Button::new(rt).frame(false)),
            }
        } else {
            ui.add(egui::Button::new(rt).frame(false))
        };
        if resp.clicked() {
            if last {
                actions.push(Action::EditPath);
            } else {
                actions.push(Action::Navigate(path));
            }
        }
    }
}

/// Boutons de barre d'en-tête sans fond tant qu'on ne les survole pas (style GNOME)
fn flat_buttons(ui: &mut egui::Ui, pal: Palette) {
    if matches!(pal.desktop, Desktop::Gnome | Desktop::OtherLinux) {
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.weak_bg_fill = Color32::TRANSPARENT;
        w.inactive.bg_stroke = egui::Stroke::NONE;
    }
}

/// Boutons ronds réduire / agrandir / fermer, dans l'ordre réglé dans GNOME
fn window_buttons(ui: &mut egui::Ui, icons: &Icons, buttons: &[WinButton], maximized: bool) {
    for b in buttons {
        let (name, fallback) = match b {
            WinButton::Minimize => ("window-minimize-symbolic", "–"),
            WinButton::Maximize if maximized => ("window-restore-symbolic", "❐"),
            WinButton::Maximize => ("window-maximize-symbolic", "□"),
            WinButton::Close => ("window-close-symbolic", "✕"),
        };
        let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
        let base = ui.visuals().text_color();
        let bg = if resp.is_pointer_button_down_on() {
            base.gamma_multiply(0.24)
        } else if resp.hovered() {
            base.gamma_multiply(0.16)
        } else {
            base.gamma_multiply(0.10)
        };
        ui.painter().circle_filled(rect.center(), 12.0, bg);
        icons.paint_symbolic(ui, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), name, fallback, base);
        if resp.clicked() {
            let cmd = match b {
                WinButton::Minimize => egui::ViewportCommand::Minimized(true),
                WinButton::Maximize => egui::ViewportCommand::Maximized(!maximized),
                WinButton::Close => egui::ViewportCommand::Close,
            };
            ui.ctx().send_viewport_cmd(cmd);
        }
    }
}

/// Redimensionnement par les bords quand la fenêtre n'a pas de cadre du système
fn resize_edges(ctx: &egui::Context) {
    use egui::viewport::ResizeDirection as D;
    use egui::CursorIcon as C;
    if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let r = ctx.screen_rect();
    let Some(p) = ctx.input(|i| i.pointer.hover_pos()) else { return };
    let m = 6.0;
    let (l, rt, t, b) = (p.x - r.left() < m, r.right() - p.x < m, p.y - r.top() < m, r.bottom() - p.y < m);
    let dir = match (l, rt, t, b) {
        (true, _, true, _) => Some((D::NorthWest, C::ResizeNorthWest)),
        (_, true, true, _) => Some((D::NorthEast, C::ResizeNorthEast)),
        (true, _, _, true) => Some((D::SouthWest, C::ResizeSouthWest)),
        (_, true, _, true) => Some((D::SouthEast, C::ResizeSouthEast)),
        (true, _, _, _) => Some((D::West, C::ResizeWest)),
        (_, true, _, _) => Some((D::East, C::ResizeEast)),
        (_, _, true, _) => Some((D::North, C::ResizeNorth)),
        (_, _, _, true) => Some((D::South, C::ResizeSouth)),
        _ => None,
    };
    if let Some((d, c)) = dir {
        ctx.set_cursor_icon(c);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(d));
        }
    }
}

/// « un_nom_tres_long_de_fichier.pdf » -> « un_nom_tres_l…fichier.pdf »
/// Destinations déjà prévues dans un plan avec conflits
fn planned(items: &[(PathBuf, Option<PathBuf>)]) -> Vec<PathBuf> {
    items.iter().filter_map(|(_, d)| d.clone()).collect()
}

/// Règle le conflit `i` : ignoré (retiré du plan), copie sous un nom libre, ou
/// remplacement. Remplacer un dossier par un dossier le fusionne ; un élément qui
/// contient la source (dossier parent) ne peut pas être remplacé : on garde les deux.
fn resolve(c: &mut Conflicts, i: usize, choice: Resolve) {
    let src = c.items[i].0.clone();
    let name = name_of(&src);
    let existing = c.dir.join(&name);
    match choice {
        Resolve::Skip => {
            c.items.remove(i);
        }
        // Ctrl+Z annulerait aussi ce qui était déjà là (contenu fusionné, élément
        // remplacé) : pas d'annulation pour cette opération
        Resolve::Replace if src.is_dir() && existing.is_dir() => {
            c.undo = false;
            c.items[i].1 = Some(existing);
        }
        Resolve::Replace if !src.starts_with(&existing) => {
            c.undo = false;
            c.replace.push(existing.clone());
            c.items[i].1 = Some(existing);
        }
        _ => {
            let free = ops::free_path(&c.dir, &name, &planned(&c.items));
            c.items[i].1 = Some(free);
        }
    }
}

fn short_middle(name: &str, max: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max {
        return name.to_string();
    }
    let tail = max / 3;
    let head = max - tail - 1;
    let a: String = chars[..head].iter().collect();
    let b: String = chars[chars.len() - tail..].iter().collect();
    format!("{a}…{b}")
}

fn body_size(ui: &egui::Ui) -> f32 {
    ui.style().text_styles.get(&egui::TextStyle::Body).map(|f| f.size).unwrap_or(14.0)
}

/// Tailles de texte d'après la police du système (en points)
fn apply_text_size(ctx: &egui::Context, pt: f32) {
    use egui::TextStyle as T;
    let px = (pt * 96.0 / 72.0).clamp(9.0, 30.0);
    let mut style = (*ctx.style()).clone();
    style.text_styles.insert(T::Body, FontId::proportional(px));
    style.text_styles.insert(T::Button, FontId::proportional(px));
    style.text_styles.insert(T::Small, FontId::proportional(px * 0.85));
    style.text_styles.insert(T::Heading, FontId::proportional(px * 1.4));
    style.text_styles.insert(T::Monospace, FontId::monospace(px * 0.92));
    ctx.set_style(style);
}

fn expand_tilde(s: &str) -> PathBuf {

    if let Some(rest) = s.strip_prefix('~') {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest.trim_start_matches('/'));
        }
    }
    PathBuf::from(s)
}
