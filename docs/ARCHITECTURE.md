# Architecture d'Arbora

Ce document s'adresse à qui veut lire, corriger ou compléter le code. L'utilisation de
l'application est décrite dans le [guide complet](GUIDE.md).

Arbora a été créé par Roberto Segalla (RSE), sous licence GPL-3.0
(`LICENSE`). Les constantes `app::AUTHOR` et `app::APP_NAME`, et les champs `authors` et
`license` de `Cargo.toml` portent ces informations ; la fenêtre « À propos »
(`about_ui`) les affiche avec le résumé de la licence.

Identifiants (`desktop.rs`) : `APP_ID` = `arbora` (raccourci `arbora.desktop`, icône,
identifiant de fenêtre Wayland, que GNOME relie au raccourci pour l'icône du dock),
`APP_DIR` = `arbora` (`~/.config/arbora`, `~/.local/share/arbora`). Dans un Flatpak,
l'identifiant de fenêtre est `FLATPAK_ID` et le raccourci n'est pas écrit par
l'application. Les anciens noms (`OLD_IDS` : « rse-fs », puis « fichiers ») sont
repris une fois : `migrate_old_name`
renomme les dossiers de préférences, de données et `~/.local/lib` (rclone),
`ensure_desktop_entry` retire
l'ancien raccourci et transfère le réglage « gestionnaire par défaut » ;
`migrate_dock_favorite` remplace l'ancien raccourci épinglé au dock de GNOME. Le
raccourci est écrit avant l'ouverture de la fenêtre (`main.rs`) : GNOME relie la
fenêtre à son raccourci, donc à son icône, au moment où elle apparaît. Le raccourci désigne l'icône par le chemin complet du SVG installé (`icon_ref`) : une icône ajoutée pendant la session n'est pas cherchée par son nom avant une reconnexion. L'attribut
du trousseau reste `fichiers`, pour retrouver les mots de passe déjà enregistrés.

Publication : `.github/workflows/` (vérification à chaque envoi, AppImage et .exe à
chaque étiquette `v*`), `packaging/arbora.metainfo.xml` (fiche AppStream),
`packaging/flatpak/arbora.yml.in` et `preparer-flathub.sh` (Flathub).

Sommaire : [Vue d'ensemble](#vue-densemble) · [Une image, pas à pas](#une-image-pas-à-pas) ·
[Fils de travail](#fils-de-travail) · [Modules](#modules) · [Performances](#performances) ·
[Traductions](#traductions) · [Ajouter une fonction](#ajouter-une-fonction) · [Tests](#tests) · [Dépannage](#dépannage)

## Vue d'ensemble

Arbora est un seul programme Rust, sans bibliothèque C à part celles de la fenêtre
(OpenGL, Wayland ou X11 sous Linux). L'interface est dessinée avec egui 0.29, en mode
« immédiat » : à chaque image, tout l'écran est redécrit à partir de l'état du programme.
Il n'y a pas de widgets qui vivent d'une image à l'autre comme dans GTK.

Ce mode de dessin impose deux règles, suivies dans tout le code :

1. **Une image doit être courte** (moins de 16 ms pour 60 images par seconde). Rien de
   lent ne se fait donc pendant le dessin : disque, réseau, décodage d'images et
   processus externes partent dans des fils de travail.
2. **On ne modifie pas l'état pendant qu'on le dessine.** Un clic ajoute une `Action` à
   une liste ; les actions sont appliquées après le dessin.

L'état complet tient dans la structure `FileManager` (`src/app.rs`) : dossier affiché,
éléments lus, sélection, onglets, dialogues ouverts, canaux vers les fils de travail.

## Une image, pas à pas

`FileManager::update` est appelée par eframe à chaque image. Elle fait, dans l'ordre :

1. **Lecture des résultats en attente** : réglages du système, icônes, miniatures,
   réseau, aperçu, comptages, dossier lent, copies terminées (`poll_background`,
   `poll_jobs`, `poll_network`). Ces lectures utilisent `try_recv` : elles ne bloquent
   jamais.
2. **Clavier** : `handle_keys` traduit les raccourcis en actions.
3. **Dessin** : barre latérale, barre d'outils, aperçu à droite, zone centrale, bulles
   d'état et de progression, dialogues. Chaque partie reçoit `&mut Vec<Action>`.
4. **Application des actions** : `apply` exécute chaque action (naviguer, copier,
   renommer…) et peut lancer de nouveaux travaux en arrière-plan.

Quand un fil de travail termine, il appelle `ctx.request_repaint()` : egui dessine une
nouvelle image, et l'étape 1 récupère le résultat. Sans activité, aucune image n'est
dessinée et l'application ne consomme rien.

```
 clavier, souris ──► dessin ──► Vec<Action> ──► apply ──► état (FileManager)
                       ▲                          │
                       │                          ▼
            try_recv ◄─┴──── canaux mpsc ◄──── fils de travail
```

## Fils de travail

| Travail | Où | Déclenché par |
|---|---|---|
| Lecture d'un dossier | `reload_inner` (`app.rs`) | chaque navigation ou rechargement |
| Colonnes de gauche (vue en colonnes) | `columns_view`, `col_rx` | colonne absente ou à relire |
| Aperçu du fichier sélectionné | `preview_tx` / `preview.rs` | changement de sélection |
| Miniatures (2 à 6 fils, la plus récente d'abord) | `thumbs.rs` | vignettes visibles en vue grille |
| Nombre d'éléments des sous-dossiers | `count_children` | après la lecture d'un dossier |
| Copies et déplacements | `ops.rs` | coller, glisser-déposer, Déplacer vers… |
| Compression et extraction | `spawn_task`, `poll_tasks` (`archive.rs`) | menus Compresser et Extraire, double clic |
| Barre latérale (signets, disques) | `refresh_sidebar` | toutes les 5 s au plus |
| Index des applications | `apps::AppIndex::build` | démarrage |
| Applications pour un type de fichier | `request_open_info` (un fil, dernière demande seulement) | changement de sélection |
| Index du thème d'icônes | `icons.rs` | démarrage, changement de thème |
| Réglages du système | `theme::spawn_watcher` (+ processus `dconf watch` sous GNOME) | notification de GNOME ; toutes les 3 s ailleurs |
| Surveillance du dossier affiché | `watch.rs` | toutes les 700 ms (2 s pour un partage réseau) |
| Préparation au démarrage | `theme::prefetch_*`, `icons::prefetch` | lancement, avant la fenêtre |
| Découverte et connexion réseau | `network.rs` | vue Réseau, Se connecter |
| Service D-Bus FileManager1 | `fm1.rs` | démarrage (Linux) |

Deux mécanismes évitent d'afficher un résultat périmé :

- **Numéro de demande** : l'aperçu (`preview_gen`), les comptages (`dir_gen`) et la
  lecture des dossiers (`load_gen`) portent un numéro. Un résultat dont le numéro n'est
  plus le dernier est ignoré. Le fil de l'aperçu saute même les demandes dépassées.
- **Attente courte** : la lecture d'un dossier est attendue 60 ms au plus
  (`recv_timeout`). Un dossier local arrive dans ce délai, et le code qui suit (par
  exemple sélectionner le fichier qu'on vient de créer) fonctionne comme avec une lecture
  directe. Un dossier lent arrive plus tard, sans bloquer la fenêtre.

Les copies (`ops::Running`) partagent avec l'interface deux compteurs atomiques : les
octets copiés et la taille totale. La bulle de progression les lit à chaque image. Le
bouton Annuler lève un drapeau atomique que la copie vérifie à chaque mégaoctet.

## Modules

| Fichier | Rôle | Tests |
|---|---|---|
| `main.rs` | démarrage, ligne de commande, langue, options de la fenêtre | |
| `i18n.rs` | langue du système, macros `t!` et `tf!`, dates et tailles traduites | oui |
| `i18n/table.rs` | table des traductions (français, anglais, allemand, italien) | |
| `app.rs` | interface complète, actions, onglets, glisser-déposer, annulation | |
| `ops.rs` | copies et déplacements en arrière-plan, conflits de noms, annulation | oui |
| `fs_ops.rs` | lecture des dossiers, corbeille, copie, ZIP, ouverture | |
| `natural.rs` | tri naturel et clé de recherche sans accents | oui |
| `kinds.rs` | types de fichiers d'après l'extension | |
| `preview.rs` | construction et affichage des aperçus | |
| `markdown.rs` | Markdown : analyse, rendu egui, mises en forme de l'éditeur (`apply`) | oui |
| `textenc.rs` | encodages des fichiers texte : reconnaissance et conversion | oui |
| `app/editor_ui.rs` | éditeur de texte : fenêtres, enregistrement, recherche, aide Markdown | oui |
| `office_parse.rs` | analyse des .docx et .xlsx (XML lu à la main) | oui |
| `odf.rs` | analyse des .odt, .ods, .odp vers les mêmes modèles | oui |
| `legacy.rs` | anciens .doc et .xls : conteneur OLE2, texte Word, classeur Excel (BIFF8) | oui |
| `office.rs` | dessin des pages Word et des feuilles Excel | |
| `docthumb.rs` | miniatures Word et Excel dessinées en pixels | |
| `create.rs` | création des fichiers texte, Office et OpenDocument | |
| `thumbs.rs` | file des miniatures et fils de travail | |
| `thumbcache.rs` | cache freedesktop `~/.cache/thumbnails` (MD5, PNG) | oui |
| `icons.rs` | icônes du thème, rendues à la taille exacte de l'écran | |
| `theme.rs` | styles Adwaita, Breeze, Windows 11, macOS ; polices ; surveillance | |
| `desktop.rs` | détection du système, thèmes d'icônes, intégration par défaut | oui |
| `gnome.rs` | réglages GNOME et Nautilus, signets, fichiers récents, dates | oui |
| `apps.rs` | applications installées, associations de types, terminal | oui |
| `winassoc.rs` | « Ouvrir avec » sous Windows : registre, associations propres à Arbora | oui |
| `cloudsync.rs` | dossiers synchronisés de Windows (kDrive, OneDrive…) pour la barre latérale | oui |
| `favorites.rs` | favoris | oui |
| `tags.rs` | étiquettes : attribut `user.xdg.tags`, flux NTFS, index local | oui |
| `network.rs` | partages réseau avec `gio` | oui |
| `sharepoint.rs` | disques SharePoint : réglages, rclone (connexion, montage FUSE) | oui |
| `app/sharepoint_ui.rs` | fenêtre d'ajout, menus et suivi des montages SharePoint | |
| `cryptomator.rs` | coffres Cryptomator : Cryptomator CLI (installation, déverrouillage, montage FUSE ou WinFsp, verrouillage) | oui |
| `app/cryptomator_ui.rs` | fenêtre du mot de passe et suivi des verrouillages | |
| `fm1.rs` | service D-Bus « Afficher dans le dossier » (Linux) | |
| `watch.rs` | mise à jour automatique du dossier affiché | oui |
| `settings.rs` | préférences : lecture et écriture du fichier | oui |
| `sorting.rs` | tri sur plusieurs critères (`SortChain`) | oui |
| `dialog.rs` | boîtes de question au style de GNOME (AdwAlertDialog) | |
| `dragout.rs` | glisser des fichiers hors de la fenêtre vers une autre application (Windows) | |
| `archive.rs` | reconnaissance, extraction et compression des archives | oui |
| `builtin_icons.rs` | icônes de fichiers intégrées (Windows, macOS, Linux sans thème), icônes symboliques manquantes (vue en colonnes) | |

Les modules marqués « oui » ne dépendent pas de l'interface : leurs tests tournent sans
écran avec `cargo test`.

### Dépendances

| Crate | Usage |
|---|---|
| eframe, egui_extras | fenêtre et interface, chargement des images |
| image | décodage des images et des miniatures |
| resvg | rendu des icônes SVG à la bonne taille (net en HiDPI) |
| hayro | rendu des PDF en pur Rust |
| zip | lecture et écriture des documents Office et des archives |
| serde_json | réponses de rclone (SharePoint) et de GitHub (installation de Cryptomator CLI) |
| drag (Windows) | glisser des fichiers vers une autre application (OLE, DoDragDrop) |
| dirs | dossiers personnels (Documents, Téléchargements…) |
| chrono | dates locales |
| zbus (Linux) | D-Bus en pur Rust : thème du portail, FileManager1 |
| trash (Windows, macOS) | corbeille du système |

## Performances

### Vues virtualisées

`list_view` et `grid_view` ne créent que les éléments visibles. La structure `Geom`
calcule la place de n'importe quel élément à partir de son rang :

```rust
rect(k) = origine + (colonne × pas_x, rangée × pas_y)
```

La vue réserve la hauteur totale (`allocate_space`), puis parcourt seulement
`geom.range(zone_visible)`. Le même calcul sert au lasso : seules les rangées touchées par
le rectangle sont examinées. Le départ du lasso est mémorisé par rapport au contenu, il
suit donc le défilement.

En grille, chaque case est mise en page par `tile_layout` : rectangle de l'icône, nom
(mise en page en cache) et zone sensible `hit`, qui entoure l'icône et le nom au plus
près. Seule cette zone reçoit les clics, le survol et le dépôt ; le lasso utilise la
case réduite de `Geom::inset`.

Le fond de la vue est enregistré **avant** les éléments (`ui.interact` sur toute la zone
visible). egui donne la priorité au dernier enregistré : un élément gagne là où il est, le
fond reçoit tout le reste, y compris les espaces entre les vignettes.

### Démarrage

`main` lance trois travaux avant de créer la fenêtre, qui prend elle-même 100 à 300 ms
(OpenGL, Wayland) :

- `theme::prefetch_fonts` : index des polices installées (nom de fichier vers chemin).
  Les dossiers sont parcourus sans appel système par fichier (`DirEntry::file_type`).
- `theme::prefetch_system` : premiers réglages du système (`gsettings`, portail).
- `icons::prefetch` : index du thème d'icônes par défaut.

Chaque résultat est déposé dans un `static Mutex<Option<Receiver<…>>>` que le code de
l'interface reprend ensuite. Quand l'interface en a besoin, le travail est en général
déjà fini.

### Mise à jour automatique

`watch.rs` compare la date de modification du dossier affiché, que le système change à
chaque ajout, retrait ou renommage. En cas de changement, `poll_background` relit le
dossier en mode discret (`soft_reload`) : l'ancien contenu reste affiché pendant la
lecture et l'aperçu du fichier sélectionné est gardé (`keep_preview`). La date lue au
moment du chargement (`loaded_mtime`) évite une seconde lecture après nos propres
opérations.

### Aperçu PDF net

`preview::show` calcule la largeur affichée de la page en pixels de l'écran
(points × `pixels_per_point`) et la note dans la mémoire d'egui (`PDF_PX_ID`).
`FileManager::check_pdf_size` compare avec la largeur du rendu : au-delà de 12 %
d'écart, la page est redessinée par le fil de l'aperçu à la bonne taille. La texture
est ainsi affichée pixel pour pixel, sans réduction floue ou crénelée.

Quand le panneau d'aperçu et l'aperçu rapide (Espace) montrent la même page, chacun
note sa largeur dans la même image : la plus grande l'emporte. Avant, la dernière
écrite gagnait, et l'aperçu rapide pouvait agrandir un rendu fait pour le panneau.
Le panneau réduit alors la grande texture ; les textures des PDF et des photos ont
des mipmaps (`preview::SMOOTH`) pour que cette réduction reste propre.

Les images et les pages sont peintes à une position arrondie au pixel de l'écran
(`preview::snap`). Avec une mise à l'échelle fractionnaire (125 %, 150 %), un
rectangle placé à cheval sur deux pixels serait interpolé, donc flou. Pour la même
raison, `image_size` montre une image à un pixel d'image par pixel d'écran au plus :
par défaut egui compte un pixel par point et agrandit donc l'image du facteur
d'échelle.

### Miniatures

Les demandes vont dans une pile commune aux fils de travail : la plus récente est
traitée d'abord, donc les vignettes visibles avant celles déjà dépassées. Chaque
demande porte le numéro du dossier (`Thumbs::gen`) ; celles d'un dossier quitté sont
abandonnées. `Thumbs::poll` crée au plus 12 textures par image.

### Documents LibreOffice

`odf.rs` lit `styles.xml` puis `content.xml`. Les styles sont rangés par
« famille/nom » et résolus en suivant leurs parents jusqu'au style par défaut de la
famille. Les tailles relatives (« 130% ») sont calculées par rapport au parent. Les
documents donnent un `DocModel` (Writer, Impress) ou un `SheetModel` (Calc), dessinés
par `office.rs` comme pour Word et Excel. Dans Calc, le texte des cellules est celui
que LibreOffice a enregistré pour l'affichage : aucun format de nombre à recalculer.

### Anciens formats Office

`legacy.rs` lit d'abord le conteneur OLE2 (`Cfb`) : en-tête, table d'allocation des
secteurs, répertoire, et mini-flux pour les petits flux. Ensuite :

- **Word** : le FIB donne l'emplacement de la table des morceaux (*piece table*), qui
  dit où se trouve chaque morceau du texte et s'il est en 8 bits (Windows-1252) ou en
  UTF-16. Les propriétés de paragraphe (PAPX) disent si un paragraphe est dans un
  tableau, s'il termine une ligne, son style de titre et son alignement.
- **Excel** : le flux `Workbook` est une suite d'enregistrements BIFF. La partie
  globale donne les polices, formats de nombres, styles de cellules (XF), palette, la
  table des chaînes partagées (qui peut continuer dans des enregistrements CONTINUE)
  et la position de chaque feuille. Les valeurs sont mises en forme par
  `office_parse::format_number`, comme pour .xlsx.

Les tests utilisent deux fichiers enregistrés par LibreOffice, dans `tests/fixtures/`.

### Tri sur plusieurs critères

`sorting::SortChain` est une liste de 1 à 4 niveaux (critère et sens). `compare`
parcourt les niveaux jusqu'au premier qui départage, puis le nom en dernier recours.
Les éléments exposent leurs valeurs par le trait `Sortable` (implémenté pour `Entry`) :
clé de nom précalculée, libellé de type statique, taille, date. Le tri d'un dossier de
50 000 éléments ne fait donc aucune allocation. Toute modification passe par
`FileManager::set_sort`, qui trie, puis enregistre la chaîne dans les préférences
(`tri = type+,date-,nom+`).

### Taille des icônes de la grille

`grid_icon_px()` rend `settings.grid_icon` (préférence `taille_icones_grille`), ou la
taille de GNOME si elle vaut 0. Les tailles passent par les crans de `GRID_ZOOM` (32 à
256 px) : chaque taille d'icône est rastérisée une fois et gardée, une taille libre
en créerait une nouvelle à chaque pas du geste. Les miniatures (256 px) sont seulement
mises à l'échelle.

Ctrl+plus, Ctrl+moins et Ctrl+0 arrivent par `handle_keys` (`Action::GridZoom`,
`GridZoomReset`) ; le zoom de toute l'interface d'egui sur ces touches est coupé dans
`FileManager::new`. Ctrl+molette et le pincement donnent `zoom_delta`, accumulé dans
`zoom_acc` par `wheel_zoom` : un cran chaque fois que le geste dépasse 15 %. La
glissière du menu de tri envoie `GridZoomSet`. Après chaque changement, la sélection
est ramenée à l'écran.

### Fenêtre de conflit

Les descriptions des deux éléments (taille, date, nombre d'éléments d'un dossier) sont
lues une fois par conflit (`Conflicts::info`) : avant, la fenêtre relisait le contenu des
dossiers à chaque image, ce qui la figeait sur un gros dossier ou un disque réseau.

### Recherche à la frappe

Comme Nautilus : dans `handle_keys`, quand aucun champ de saisie n'a la main
(`wants_keyboard_input`, éditeur, boîtes) et sans Ctrl ni Alt, les événements
`Event::Text` ouvrent la recherche et s'ajoutent à `search` ; le champ prend la main
avec le curseur placé à la fin (`TextEdit::store_state`). L'espace seul reste l'aperçu
rapide. La recherche suit ensuite son cours normal (`search_tick`, portée choisie).

### Ouverture d'un fichier

`open_file` ne lance plus rien à l'aveugle. Sous Linux, un fil appelle
`apps::open_checked` : type MIME (`gio info`), application par défaut lue comme GNOME
(`open_with`, mimeapps.list), puis `gio launch` attendu au plus 8 s (`run_checked` lit
le code de retour et la dernière ligne d'erreur ; au-delà, un fil attend la fin pour ne
pas laisser de zombie). Sans liste d'applications (pas encore chargée) : `gio open`,
puis `xdg-open`. Les commandes passent par `apps::user_command`, qui retire APPIMAGE,
APPDIR, ARGV0 et OWD : une autre AppImage lancée avec ces variables héritées se trompe de
dossier. Le résultat revient par `OpenDone` (`poll_open_done`) : sans application
(`OpenError::NoApp`), la boîte « Ouvrir avec » s'ouvre avec une explication (`note`) et
la case « Toujours » cochée ; en cas d'échec (`Failed`), avec le message.

Sous Windows, `fs_ops::open_default` appelle `ShellExecuteW` (verbe « open ») au lieu de
`explorer chemin`, qui ouvrait parfois un dossier et ne signalait jamais d'échec. Les
codes 31 et 27 (aucune association) deviennent `ErrorKind::Unsupported`, et Arbora ouvre
« Ouvrir avec ».

Le délai du double clic d'egui (0,3 s) est remplacé dans `apply_gs` par celui du
système : clé `org.gnome.desktop.peripherals.mouse double-click` (400 ms par défaut) ou
`GetDoubleClickTime` sous Windows, borné entre 200 et 1500 ms
(`input_options.max_double_click_delay`).

« Autre commande… » (Linux) écrit un raccourci `arbora-<commande>.desktop` dans
`~/.local/share/applications` (`apps::custom_app`, `NoDisplay=true`, type MIME du
fichier) : `gio launch` et mimeapps.list le traitent comme une application.
« Afficher toutes les applications » (Windows) lit `HKCR\Applications` et les deux
`App Paths` avec `reg query /s` (`winassoc::all_apps`, analyse testée sous Linux).

### Éditeur de texte

Chaque document ouvert est un `Editor` (app/editor_ui.rs) dessiné dans une
`egui::Window` dans la fenêtre d'Arbora ; `editors_ui` les parcourt à chaque image.
La fenêtre est découpée avec des panneaux egui dessinés à l'intérieur
(`show_inside`) : barre d'état en bas (`TopBottomPanel`), volet de droite redimensionnable
pour l'aperçu ou l'aide (`SidePanel`, sa poignée sert de séparation), texte au centre
(`CentralPanel`), chacun avec son fond (champ de saisie pour le texte, fenêtre pour
l'aperçu). La zone de texte est un `TextEdit` multiligne avec un `layouter` (largeur
infinie sans retour à la ligne). Les numéros de ligne sont peints après coup dans une
marge, à partir des rangées du `galley` (`ends_with_newline` marque la fin d'une ligne
du fichier), et seulement pour les rangées visibles. Le nombre de caractères et de
lignes est compté une fois par changement (`stats`, clé `version`), pas à chaque image. Pendant la saisie, `editor_focus` coupe les raccourcis du
gestionnaire (`handle_keys`) ; les raccourcis de l'éditeur (Ctrl+S, F, B, I, K) sont
pris avec `consume_shortcut` avant le `TextEdit`. La sélection se lit et s'écrit par
`TextEdit::load_state` et `store_state` (`CCursorRange`, en caractères).

Lecture (`textenc::decode`) : BOM UTF-8 ou UTF-16, UTF-16 sans BOM deviné par les
octets nuls d'un même côté, UTF-8 valide, sinon Windows-1252 ; fins de ligne
majoritaires, ramenées à LF pour l'édition. Écriture (`textenc::encode`) : l'encodage
et les fins de ligne choisis, avec le nombre de caractères impossibles (remplacés par
« ? » après confirmation). `fs::write` sur place, pas de fichier temporaire renommé :
le fichier garde ses attributs étendus (étiquettes) et son inode (kDrive).

Toutes les 2 s, la date du fichier est comparée : rechargé s'il n'y a pas de
changements, sinon question. La fermeture d'Arbora avec des documents modifiés est
annulée (`ViewportCommand::CancelClose`) et `quit_ui` pose la question.

`markdown::apply` (testée) fait les mises en forme : entourer la sélection (en
laissant les espaces dehors, ou en enlevant les marques si elles y sont déjà),
préfixer les lignes (titres qui se remplacent, listes numérotées 1, 2, 3, retrait si
toutes les lignes l'ont déjà), insérer des blocs précédés d'une ligne vide. L'aperçu
en direct garde le résultat de `markdown::parse` tant que `version` ne change pas.

Réglage `editeur_texte` (« systeme » par défaut, ou « arbora ») : `open_file` passe
alors les fichiers texte (`editor_ui::editable` : types Text et Code de `kinds`, plus
csv, srt…) à l'éditeur. Dans « Ouvrir avec », l'éditeur est une application de plus
(`ARBORA_EDITOR`).

### Aperçu Markdown

`markdown::parse` découpe le texte en blocs (titres # et soulignés, paragraphes, code
``` ou indenté, citations, listes à puces, numérotées et cases à cocher, tableaux,
traits, en-tête YAML) ; `markdown::inline` découpe une ligne en morceaux (gras,
italique, barré, code, liens, images remplacées par leur texte). « _ » au milieu d'un
mot et les délimiteurs sans fermeture restent du texte. `markdown::show` dessine avec
egui (`horizontal_wrapped` par ligne, `hyperlink_to` pour les liens). Pas de HTML.

### « Ouvrir avec » sous Windows

Windows 10 et 11 protègent l'application par défaut par une empreinte que seul
l'Explorateur sait calculer : un autre programme ne peut pas la changer, et la boîte
`OpenAs_RunDLL` qu'il ouvre ne retient pas le choix. Arbora garde donc ses propres
associations (`winassoc.rs`, fichier `associations` à côté des préférences, une ligne
« .ext = nom | commande »).

La boîte « Ouvrir avec » est la même que sous Linux (`OpenDialog`, champ `win`). Les
applications Windows y prennent la forme d'un `apps::AppInfo` dont l'identifiant est
la ligne de commande. `winassoc::candidates` lit le registre dans un fil (`reg query`
sans fenêtre) : `UserChoice`, type de l'extension, `OpenWithProgids`, `OpenWithList`,
puis `Applications\<exe>` et `App Paths`. Les applications du Store (AppX) sont
laissées à la boîte de Windows. `open_file` passe par l'association avant
`fs_ops::open_default`. L'analyse (sortie de `reg`, %1, %VAR%, noms) est testée sous
Linux.

### Conflits de noms

`ops::plan_conflicts` associe chaque source à sa destination, ou à `None` quand le
nom est déjà pris. S'il y a des `None`, `transfer` ne lance rien et ouvre la boîte
`conflicts_ui` (struct `Conflicts`), qui règle les conflits un par un ou tous d'un
coup. Remplacer ajoute la destination à `replace` : le fil de copie la met à la
corbeille (ou la supprime si la corbeille n'est pas disponible) juste avant de copier.
Fusionner garde la destination telle quelle : la copie récursive crée les dossiers
manquants et écrase les fichiers du même nom ; un déplacement qui ne peut pas
renommer sur place passe par copie puis suppression. Ces deux choix coupent
l'annulation de l'opération (Ctrl+Z supprimerait aussi l'ancien contenu).

### Disques SharePoint

Repris de l'application « Disques SharePoint ». `sharepoint.rs` ne dépend pas de
l'interface : réglages (`load`, `save`, format « [Nom] » + « clé = valeur », reprise
de l'ancien `config.toml`), nettoyage des adresses (`clean_site_url`, sous-sites
compris), rclone (`mount`, `unmount`, `run_setup`). `bin()` cherche le rclone livré avec
l'ancienne application, puis le PATH, puis Homebrew.

La connexion suit le mode non interactif de rclone : `config create … --non-interactive`,
puis une réponse par question (`answer_for`) avec `config update --continue`. Elle tourne
dans un fil et parle à la fenêtre par `SetupEvent` (étapes, lien de connexion, choix
de la bibliothèque, fin). Annuler tue le processus rclone ; une connexion à moitié créée
est retirée.

Dans l'interface (`app/sharepoint_ui.rs`), montage et démontage tournent dans des fils et
reviennent par `sp_rx` (`SpDone`). Un disque non monté est un élément `sharepoint://nom`
dans la vue Réseau ; dans la barre latérale, c'est son dossier : `navigate` et `open`
reconnaissent les deux (`sp_target`) et montent avant d'ouvrir. Le montage à l'ouverture
de session est un raccourci `~/.config/autostart/arbora-sharepoint.desktop` qui lance
`arbora --mount-sharepoint`, tenu à jour à chaque enregistrement. Linux seulement
(`sharepoint::supported`).

### Dossiers synchronisés (Windows)

kDrive, OneDrive ou Nextcloud ne créent pas de lettre de disque : l'Explorateur les
montre dans son volet de navigation. `cloudsync::folders` lit les deux listes de
Windows avec `reg query`, dans le fil qui prépare la barre latérale (`side_items`) :
les racines des fichiers à la demande (`SyncRootManager\…\UserSyncRoots`, valeur par
compte) et les entrées épinglées du volet (`Desktop\NameSpace\{CLSID}`, dossier dans
`Classes\CLSID\{CLSID}\Instance\InitPropertyBag\TargetFolderPath`). Les variables
(%USERPROFILE%) sont remplacées, les doublons écartés, et seuls les dossiers accessibles
restent. La sortie de `reg` est dans la page de code OEM (850 en Suisse) :
`winassoc::console_text` la convertit, sinon un chemin accentué n'était plus trouvé.
`cloudsync::parse` est testé sur des sorties de `reg` réelles.

### Glisser vers une autre application (Windows)

winit reçoit les fichiers déposés mais ne sait pas en envoyer. `drag_and_drop` (app.rs)
surveille le glisser interne : si le pointeur quitte la fenêtre (position hors de
`screen_rect` ou absente) bouton enfoncé, il range les chemins dans `drag_out`.
`update` appelle alors `dragout::start` avec la fenêtre (`eframe::Frame`, qui fournit le
handle Win32) : la crate `drag` lance `DoDragDrop`, toujours en copie, avec l'icône
d'Arbora en 64 px. L'appel bloque jusqu'au dépôt ; Windows garde la souris pendant ce
temps et egui ne voit pas le bouton relâché, d'où la remise à zéro du pointeur
(`input_mut`). Sous Linux, `dragout::supported` est faux : la crate `drag` y demande une
fenêtre GTK, que winit n'a pas.

### Coffres Cryptomator

Arbora ne contient aucun code de chiffrement : `cryptomator::unlock` lance
`cryptomator-cli unlock --password:stdin --mounter=<montage> --mountPoint=<dossier> <coffre>`,
écrit le mot de passe sur l'entrée standard puis la ferme, et efface le mot de passe de
la mémoire (`wipe`, écriture volatile). Le montage est choisi dans la sortie de
`cryptomator-cli list-mounters` (une fois par programme) : FUSE sous Linux, WinFsp en
disque local puis en disque réseau sous Windows, jamais WebDAV. Le coffre est prêt quand
la sortie contient « Unlocked and mounted » ou que le dossier est monté (`/proc/mounts`
sous Linux ; sous Windows le dossier, retiré avant, n'existe que monté, car WinFsp veut
un dossier qui n'existe pas). Les deux sorties du processus sont lues jusqu'au bout par
deux fils, même après le montage : un tuyau plein bloquerait Cryptomator CLI.

`navigate` reconnaît un coffre (`vault.cryptomator` présent, un seul appel système) et
ouvre la fenêtre du mot de passe (`cm_target`, `cm_open`). Le déverrouillage tourne dans
un fil ; la fenêtre attend son résultat. Verrouiller (`cryptomator::lock`) revient à
faire Ctrl+C dans le terminal de Cryptomator CLI, qui démonte puis se termine. Linux :
`fusermount3 -u` d'abord (refusé proprement si un fichier est ouvert, avec la même
fenêtre « forcer » que SharePoint), puis SIGINT. Windows : le programme tourne sans
fenêtre (`CREATE_NO_WINDOW`) ; Arbora s'attache un instant à sa console
(`AttachConsole`, `GenerateConsoleCtrlEvent`, `FreeConsole`, module `win`). S'il tourne
encore après 10 s, des fichiers sont ouverts : Arbora propose de forcer (arrêt immédiat).

Installation (`cryptomator::install`, dans un fil) : `curl` (présent sous Linux et dans
Windows 10 et 11) lit la dernière version sur l'API de GitHub, télécharge l'archive de
ce système (`-linux-x64.zip`, `-linux-aarch64.zip`, `-win-x64.zip`) à côté du dossier
final, vérifie sa taille, la décompresse avec la crate `zip` dans un dossier temporaire
puis remplace l'ancien dossier. Seules les adresses du dépôt officiel sont acceptées.
Sous Linux, les droits d'exécution du lanceur et de Java sont rétablis au besoin. Sous
Windows, WinFsp manquant est installé par `winget install --id WinFsp.WinFsp`.

Sous Linux, chaque fenêtre d'Arbora est un processus et la liste des coffres ouverts
est propre à un processus. `cryptomator::rescan` lit `/proc/*/cmdline` et retrouve les
processus `cryptomator-cli unlock` dont le montage est sous `~/.local/share/arbora/coffres` :
coffres ouverts par une autre fenêtre ou restés ouverts après un arrêt brutal. Il tourne
au démarrage, dans le fil de la barre latérale et avant de demander un mot de passe. À la
fermeture (`Drop`), `lock_all` verrouille les coffres de la fenêtre et ceux dont le
processus parent n'est plus un Arbora (`/proc/<pid>/stat`), pas ceux d'une autre fenêtre
encore ouverte. Pas de `rescan` sous Windows. Pas de coffres sous macOS
(`cryptomator::supported`).

### Étiquetage d'une sélection, récursif ou non

« Appliquer » dans le dialogue des étiquettes calcule deux listes : à ajouter (cases
cochées) et à retirer (cases décochées qu'au moins un élément portait). `start_tag_edit`
lance un `TagJob` : `tags::items_under` liste les éléments (le contenu des dossiers si
l'option récursive est cochée), puis `tags::edit_many` les modifie et renvoie les
étiquettes d'avant pour Ctrl+Z (`Undo::Tags`). `TagJob::total` est atomique, car il
n'est connu qu'après le parcours.

### Place de l'aperçu dans le panneau

`preview_panel` calcule la hauteur de l'aperçu à chaque image (hauteur du panneau moins
la place des informations, plus une ligne pour la navigation d'un PDF de plusieurs
pages) et la transmet par `preview::set_panel_height` ; `preview::show`, `show_docx` et
`show_sheet` la lisent avec `panel_height`. Dans le panneau, les informations passent
par `compact_info` (une ligne, puis « Détails » replié) ; l'aperçu rapide garde la
grille complète.

### Ordre des noms

`natural::compare` suit le choix du menu de la vue (`set_windows_order`, un booléen
atomique lu à chaque comparaison, réglage `ordre_noms`, par défaut celui du système) et
appelle `compare_gnome` ou `compare_windows`. `compare_windows` imite StrCmpLogicalW de
l'Explorateur : nombres par valeur, puis classes signes < chiffres < lettres (ordre des
signes de la table de Windows), tiret et apostrophe ignorés, puis zéros en tête, accents
et casse en cas d'égalité, sans allocation hors des nombres. `compare_gnome` reproduit `g_utf8_collate_key_for_filename` de GLib, utilisé par
Nautilus : le nom est coupé en morceaux (point, nombre, texte), comparés dans l'ordre ;
un point passe avant un nombre, un nombre avant du texte ; les nombres par valeur ; le
texte par niveaux comme la collation de glibc : lettres seules sans accents ni casse
(ponctuation et espaces ignorés), puis accents, puis casse (minuscule d'abord), puis
texte exact. Les lettres sont rangées dans un tampon sur la pile (64 caractères) : pas
d'allocation pour les noms courants ; les niveaux 2 à 4 ne sont calculés qu'en cas
d'égalité. `nautilus_sort` (app.rs) traduit les réglages de tri de Nautilus ;
`Action::SortReset` y revient en vidant le tri propre à Arbora.

`sorting::compare_items` est la comparaison complète d'une vue (appelée par
`sort_list`) : dossiers d'abord si demandé, puis la chaîne. Avec « Dossiers toujours par
nom » (`set_dirs_by_name`, booléen atomique, réglage `dossiers_par_nom`), les dossiers
passent avant les fichiers et se comparent par `natural::compare` ; seuls les fichiers
suivent la chaîne. `Action::DirsByName` change le réglage et retrie la vue et les
colonnes ; `Action::SortReset` le remet à non.

### Recherche dans les sous-dossiers et « Partout »

`search.rs` (sans dépendance d'interface) : `Query` lit le texte (mots et `#étiquettes`,
comparés après `natural::sort_key`), `run` cherche dans un fil. Avec une étiquette, il
part de `tags::known_items` (index) puis parcourt les dossiers ; sinon il parcourt
seulement. Parcours en largeur d'abord, sans suivre les liens, sans éléments cachés,
dossiers techniques ni dossiers exclus ; un `DirReader` par dossier lit les étiquettes
seulement si la requête en contient. Les `Entry` sont construites dans le fil et
envoyées par paquets (200 éléments ou 120 ms), jusqu'à `MAX_RESULTS`.

Côté `app.rs`, la vue des résultats est un emplacement virtuel `search:///` qui n'entre
pas dans l'historique (`navigate`, `go_back`). `search_tick`, appelé à chaque image,
attend 200 ms après la dernière frappe, lance `start_search` (dossier de départ gardé
dans `search_origin`), reçoit les paquets (`poll_search`, doublons écartés par
`SearchRun::have`) et revient au dossier de départ (`exit_search`) quand le champ est
vidé ou la portée « Ce dossier » choisie. `reload_inner` relit les résultats sans
relancer la recherche. La portée, les dossiers « Partout » et les exclusions sont des
préférences (`portee_recherche`, `recherche_partout`, `recherche_ignorer`).

### Étiquettes

`tags.rs` ne dépend que de la bibliothèque standard. Il cache trois manières de
garder les étiquettes derrière `read`, `write` et `copy` :

- Linux : attribut étendu `user.xdg.tags` (valeurs séparées par des virgules, le format
  de Dolphin), par `getxattr`, `setxattr` et `removexattr` de la glibc déclarées dans
  le module, sans crate en plus ;
- Windows : flux NTFS `fichier:user.xdg.tags`, même contenu. Écrire un flux change la
  date de modification sous NTFS : elle est remise ensuite ;
- sinon, ou quand le support répond « non pris en charge » (`ENOTSUP`, `ENOSYS`,
  code Windows 123 ou 50) : index local.

L'index (`~/.local/share/arbora/etiquettes`, texte, une ligne par entrée) tient trois
listes : `D` les étiquettes et leur couleur (0 à 15 : 0 à 7 dans l'ordre du Finder, 8 à 15 propres à Arbora), `L` les
étiquettes gardées seulement ici, `K` les fichiers étiquetés déjà vus sur le disque.
Il est protégé par un verrou, car `fs_ops::read_dir` lit les étiquettes dans le fil de
lecture des dossiers (`Entry::tags`). `DirReader` n'essaie l'attribut qu'une fois par
dossier sur un support qui n'en a pas. Les lignes `L` et `D` sont écrites tout de
suite ; les lignes `K`, qui changent en parcourant les dossiers, au plus toutes les
deux secondes (`save_if_dirty`, appelé à chaque image).

Au premier démarrage, `ensure_defaults` crée les cinq étiquettes de statut (noms
traduits) et écrit une ligne `S` : supprimées ensuite, elles ne reviennent pas.
`load_rules` lit le fichier de règles personnel (`~/.config/arbora/etiquettes-regles`,
format « [Nom] » + « clé = valeur », modèle dans `docs/etiquettes-regles.exemple`) :
ses étiquettes entrent dans la liste avec leur couleur de départ, et ses mots-clés
(`Rule::words`, `Rule::folders`) sont gardés pour les suggestions.

Pour la vitesse, rien n'est recalculé à chaque image. `tags::generation()` change à
chaque enregistrement de l'index (`Store::save`) ; la barre latérale garde ses groupes
(`tag_side`, construits par `sidebar_groups`) tant que ce numéro ne bouge pas.
`dot_color`, appelé pour chaque élément affiché, lit une table propre au fil
d'interface, reconstruite à chaque changement de numéro : ni verrou ni allocation dans
le cas courant. Les facettes repliées sont des lignes `C` de l'index.

« Suggérer des étiquettes » : `tags::files_under` liste les fichiers (dossiers
parcourus, 5000 au plus), `preview::plain_text` lit le texte (archives Office et
OpenDocument comme pour l'aperçu, PDF par `pdftotext` s'il est installé, 200 000
caractères au plus), `tags::suggest` applique les règles : dossier 3 points, nom 2,
texte 1 par mot (3 au plus). Textes comparés après `fold` (minuscules, sans accents) ;
un mot de règle tout en majuscules est un sigle, cherché tel quel ; les mots sont
entiers (`has_word`). Dans une facette exclusive (« Type »), seule la meilleure
suggestion est cochée d'avance. L'analyse tourne dans un fil (`SuggestJob`) ; la
vérification (`SuggestReview`) écrit directement et empile un `Undo::Tags`.

Export et import : `export_text` écrit un en-tête reconnaissable, les lignes `D` et
`H`, puis `T chemin étiquettes` pour chaque élément de l'index relu sur le disque ;
`portable` remplace le dossier personnel par « ~ ». `parse_export` refuse un fichier
sans l'en-tête. `import` tourne dans le fil d'un `TagJob` (`op: None`) : il ajoute les
étiquettes sans en retirer, compte les absents (`Applied::missing`) et renvoie les
étiquettes d'avant pour Ctrl+Z.

La vue d'une étiquette est un emplacement virtuel `tag:///nom` (`tags::tag_path`),
traité comme Favoris : `reload_inner` relit chaque élément de `tags::find` et écarte
ceux qui n'ont plus l'étiquette. `ops::copy_progress` appelle `tags::copy` après chaque
fichier et dossier copié (`fs::copy` ne recopie pas les attributs) ; renommages et
déplacements appellent `tags::moved`, comme pour les favoris.

Renommer, fusionner et supprimer passent par `tags::TagOp`. `indexed` donne tout de
suite les éléments connus ; `scan` parcourt en plus les dossiers retenus (lignes `R`
de l'index), dans un fil, sans suivre les liens. `apply` change les éléments dans un fil
(`TagJob` dans `app.rs`, affiché dans le panneau des opérations) et renvoie leurs
étiquettes d'avant ; `finish` met ensuite la liste des étiquettes à jour. Ctrl+Z passe
par `ops::Undo::Tags` : `tags::undo` réécrit les étiquettes d'avant et remet la liste
(`Snapshot`). Les étiquettes masquées (lignes `H`) restent sur les fichiers ;
`visible_defs` les écarte de la barre latérale, du dialogue et des pastilles. La fenêtre
« Gérer les étiquettes » est une suite d'étapes (`MgrStep` : liste, nouveau nom,
vérification).

### Vue en colonnes

`ViewMode::Columns`, dessinée par `columns_view`. Les colonnes vont de `col_root`
jusqu'au dossier affiché (`column_dirs`). `col_root` ne change pas tant qu'on reste
dans son arbre ; sinon `sync_col_root` (appelé à chaque chargement) repart du dossier
personnel, ou du dossier affiché s'il est ailleurs, dans la corbeille ou dans une vue
spéciale (`column_root`).

La dernière colonne est le dossier affiché : `entries`, `visible()`, la sélection
multiple et le glisser-déposer, comme les autres vues. Les colonnes de gauche viennent
de `col_cache`, rempli par des fils (`col_tx` / `col_rx`, relevé dans
`poll_background`). `col_fresh` note les colonnes déjà relues depuis le dernier
chargement : on ne relit pas à chaque image, mais une actualisation, un changement de
fichiers cachés ou une navigation relit tout, en gardant l'ancien contenu à l'écran en
attendant. Le cache ne garde que les colonnes affichées. Chaque colonne est une
`ScrollArea` verticale virtualisée par `Geom`, identifiée par son dossier : elle garde
sa position de défilement.

En se déplaçant dans l'arbre (`navigate`, `go_back`, `go_forward`), `reuse_columns`
évite toute colonne vide : le dossier quitté passe dans `col_cache` avec son contenu
déjà lu (on est descendu), et le dossier atteint reprend sa liste du cache s'il était
une colonne de gauche (lecture « douce », l'affichage reste en place pendant la
relecture). Les clics tenus jusqu'à 2 s comptent comme des clics
(`input_options.max_click_duration`, 0,8 s par défaut dans egui).

Les clics passent par `column_clicks` : un dossier s'ouvre au premier clic
(`Action::Open`), un fichier d'une colonne de gauche donne `Action::ColumnSelect`
(aller dans ce dossier, puis sélectionner le fichier). Comme la lecture d'un dossier
peut arriver après coup, la sélection voulue attend dans `pending_select` et
`finish_load` l'applique (même mécanisme pour « remonter et garder sélectionné le
dossier d'où l'on vient »). → appelle `Action::ColumnEnter`, ← appelle `go_up`.

### Onglets

`FileManager` garde l'état de l'onglet actif dans ses propres champs (`current`,
`back`, `selection`…). `tabs[tab]` n'en est qu'une copie, mise à jour au changement
d'onglet (`snapshot`). Chaque `Tab` a un identifiant stable (`id`) : c'est lui qui
identifie l'onglet pour egui, si bien qu'un onglet qu'on glisse reste « tenu » même
quand sa place dans la liste change. Les onglets fermés vont dans `closed_tabs`
(Ctrl+Maj+T) ; les dossiers des onglets sont enregistrés à la fermeture
(`onglets = …`) et rouverts par `restore_tabs`.

### Autres choix

- **Clé de tri précalculée** (`Entry::key`, `natural.rs`) : le tri compare des chaînes
  déjà prêtes, sans allocation, et la recherche n'alloue rien par fichier.
- **Icônes** : chaque icône est rendue une fois par taille en pixels, puis retrouvée par
  son nom sans allocation (`Icons::raster`).
- **Noms des vignettes** : le raccourci au milieu (« Rapport trim…tre 2.pdf ») est cherché
  par dichotomie une seule fois par nom et par largeur, puis gardé en cache.
- **Chemins système** : la corbeille et les dossiers personnels sont calculés une fois
  (`OnceLock`).
- **Réglages GNOME** : `dconf watch /` prévient à chaque changement. Le processus est
  arrêté à la fermeture (`Drop for FileManager`). Sans dconf, retour à la lecture toutes
  les 3 secondes.
- **Molette** : `raw_input_hook` double les pas de la molette (unités « ligne ») avant
  qu'egui ne les traite. Le pavé tactile, qui envoie des points, n'est pas touché.
- **Copies** : la taille totale est calculée dans le fil de copie. Un déplacement sur le
  même disque est un simple renommage, sans parcours du dossier.
- **Compilation** : `lto = "fat"` et `codegen-units = 1` en version finale. En
  développement, les dépendances sont optimisées (`[profile.dev.package."*"]`) pour que
  les PDF et les images restent rapides avec `cargo run`.

### Mesurer

```
FICHIERS_DEBUG=1 cargo run --release
```

Le terminal affiche la durée de lecture de chaque dossier et chaque image qui dépasse
16 ms, avec le nombre d'éléments et la vue utilisée.

## Traductions

Le français est la langue du code : chaque texte affiché est écrit en français, dans
une macro. `t!("Ouvrir")` rend un `&'static str` ; `tf!("« {} » créé", nom)` rend un
`String` avec les valeurs. La macro passe par `i18n::tr`, qui cherche la ligne du texte
dans `i18n/table.rs` (index `HashMap` construit une fois) et rend la colonne de la
langue active. En français, aucune recherche n'est faite. Un texte absent de la table
s'affiche en français.

La langue active est un `AtomicU8` : `i18n::apply` le règle au démarrage (`main.rs`,
d'après les préférences ou le système) et quand on change la langue dans les
Préférences. Comme l'interface est redessinée à chaque image, tout suit aussitôt. Ce
qui est gardé en mémoire (barre latérale, aperçu, nom du terminal) est recalculé à ce
moment.

Dans une traduction, `{}` prend les valeurs dans l'ordre ; `{0}`, `{1}`… permettent de
les mettre dans un autre ordre. Les dates courtes (`i18n::day_month`), le format des
dates détaillées et les unités de taille dépendent aussi de la langue.

Ajouter un texte : l'écrire dans `t!` ou `tf!`, puis ajouter sa ligne dans
`i18n/table.rs`. Le test `table_complete` relit les sources et signale tout texte
sans traduction ; `table_coherent` vérifie qu'aucune langue ne manque et que les `{}`
sont aussi nombreux partout.

Ajouter une langue : une colonne de plus dans `table.rs`, une variante dans `Lang`
(avec `code`, `native_name`, `from_code`), les mois dans `months`. Ne jamais traduire
les clés des préférences, les identifiants egui ni les valeurs comparées dans le code.

## Ajouter une fonction

### Un nouveau type de fichier à créer

1. `create.rs` : ajouter une variante à `NewKind` et l'inscrire dans `NewKind::ALL`.
   Compléter les méthodes `label`, `icon`, `extension`, `default_name`,
   `accepts_content`, puis la fonction `create`, qui écrit le fichier (voir
   `write_docx` ou `write_ods` pour un format en archive ZIP).
2. Le menu Nouveau document se met à jour seul (`new_document_items` parcourt
   `NewKind::ALL`). La liste se déplie dans le menu même plutôt que dans un sous-menu
   egui : près du bord de l'écran, celui-ci se plaçait par-dessus le menu.

### Un nouvel aperçu

1. `kinds.rs` : reconnaître l'extension si elle n'a pas encore de catégorie.
2. `preview.rs` : ajouter une variante à `Content` si aucune ne convient, la remplir dans
   `build_page` et la dessiner dans `show`. `build_page` tourne dans le fil de l'aperçu :
   on peut y lire et décoder sans retenue, mais on n'y touche pas à l'interface.

### Une nouvelle préférence

1. `settings.rs` : ajouter le champ à `Settings`, sa valeur par défaut, sa ligne dans
   `parse` et dans `to_text`. Compléter le test `aller_retour`.
2. `app.rs`, `prefs_ui` : ajouter le contrôle dans le bon groupe. Les changements
   sont détectés en comparant avec la copie de départ, puis enregistrés.
3. Utiliser `self.settings.champ` là où le réglage agit.

Un réglage commun avec Nautilus passe en plus par `Shared` : conversion avec
`GnomeSettings` et `Settings`, et clé gsettings dans `gsettings_changes`. Sous GNOME,
il est écrit par `gsettings` dans un fil ; ailleurs, dans le fichier de préférences.

### Une nouvelle question à l'utilisateur

Utiliser `dialog::alert` : titre, texte, boutons (`Look::Normal`, `Suggested` ou
`Destructive`), bouton d'annulation (Échap) et bouton par défaut (Entrée, à laisser à
`None` pour une action irréversible). La fonction renvoie le numéro du bouton choisi.
Elle est appelée à chaque image tant que la question est ouverte ; un champ de saisie
s'ajoute avec `dialog::entry` dans la fermeture `content`. Le voile qui assombrit la
fenêtre retient les clics : rien d'autre n'est cliquable pendant la question.

### Une nouvelle action

1. `app.rs` : ajouter une variante à l'énumération `Action`.
2. La produire dans un menu (`item_menu`, `background_menu`) ou dans `handle_keys`.
3. La traiter dans `FileManager::apply`. Si le travail peut être lent, le lancer dans un
   fil et récupérer le résultat dans `poll_background`, comme pour la compression.
4. Si elle modifie des fichiers, ajouter une variante à `ops::Undo` pour Ctrl+Z.

## Tests

```
cargo test
```

Sur GitHub, `.github/workflows/ci.yml` compile et teste sous Linux et compile sous
Windows à chaque envoi sur `main`. `release.yml` part d'une étiquette `v*` : il construit
l'AppImage (Ubuntu 22.04, pour rester compatible avec les distributions plus anciennes)
et le .exe (compilateur MSVC, bibliothèques C intégrées), puis crée la version.

Les tests couvrent ce qui se vérifie sans écran : traductions complètes, tri naturel, copies et déplacements
(dossier temporaire, interruption, noms en double), analyse Word et Excel, cache des
miniatures, coffres Cryptomator (ligne de commande des processus, messages, choix du montage, dernière version), réglages GNOME, fichiers .desktop et associations, favoris, réseau.

L'interface se vérifie à la main. Liste de contrôle après une modification de `app.rs` :

- ouvrir un dossier de plusieurs milliers de fichiers et faire défiler en liste, en grille et en colonnes ;
- vue en colonnes : descendre de quatre niveaux au clavier (→), revenir (←), cliquer un
  fichier dans une colonne de gauche, glisser un fichier dans le vide d'une colonne ;
- clic droit sur un élément, puis dans le vide entre deux vignettes ;
- lasso de haut en bas avec défilement automatique, puis Ctrl+lasso ;
- glisser un fichier sur un dossier, sur la barre latérale, sur un onglet ;
- copier un gros dossier, annuler, puis Ctrl+Z après une copie terminée ;
- ouvrir trois onglets, en fermer un, passer de l'un à l'autre avec Ctrl+Tab.

## Dépannage

| Symptôme | Piste |
|---|---|
| Fenêtre vide sous GNOME | le fond arrondi est peint dans une place réservée avant les panneaux (`bg_slot` dans `update`) ; ne pas le peindre après |
| Icônes floues | vérifier que l'icône passe par `Icons::raster` (rendu à la taille en pixels), pas par le chargeur d'images d'egui |
| Icône symbolique noire | `desktop::recolor_symbolic` doit trouver la couleur du SVG ; ajouter la teinte à la liste |
| Navigation lente | lancer avec `FICHIERS_DEBUG=1` et regarder si c'est la lecture du dossier ou le dessin |
| « Afficher dans le dossier » ouvre Nautilus | Nautilus tournait déjà : se déconnecter et se reconnecter |
