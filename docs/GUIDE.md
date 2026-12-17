# Arbora : guide complet

Gestionnaire de fichiers écrit entièrement en Rust, sur le modèle de GNOME Fichiers
(Nautilus). Il prend l'apparence du système où il tourne (GNOME, KDE, Windows, macOS),
montre un aperçu des fichiers comme le Finder du Mac et crée directement des documents
Word, Excel, LibreOffice ou texte. L'interface existe en français, en anglais, en
allemand et en italien ; elle prend la langue du système.

Créé par **Roberto Segalla (RSE)**.

Ce guide explique comment installer et utiliser l'application. La présentation courte est
sur la [page d'accueil](../README.fr.md). Le fonctionnement du code est décrit dans
[ARCHITECTURE.md](ARCHITECTURE.md).

Sommaire : [Installer](#installer) · [Utiliser](#utiliser) · [Raccourcis](#raccourcis) ·
[Langues](#langues) · [Intégration au système](#intégration-au-système) · [Apparence](#apparence) ·
[Performances](#performances) · [Limites](#limites) · [Fichiers du projet](#fichiers-du-projet) ·
[Publier](#publier) · [Auteur et licence](#auteur-et-licence)

## Installer

### Télécharger une version prête

Dans l'onglet **Releases** du dépôt GitHub, chaque version propose :

- `Arbora-x86_64.AppImage` pour Linux : le rendre exécutable
  (`chmod +x Arbora-x86_64.AppImage`), puis le lancer. Il s'ajoute tout seul au menu des
  applications et au dock (raccourci `~/.local/share/applications/arbora.desktop`) ;
- `Arbora.exe` pour Windows 10 et 11 : un seul fichier, rien à installer. Au premier
  lancement, Windows peut afficher « Windows a protégé votre ordinateur », parce que
  le programme n'est pas signé : cliquer sur « Informations complémentaires », puis
  « Exécuter quand même ».

**Anciens noms.** L'application s'appelait « Fichiers » jusqu'à la version 1.0, puis
« RSE-FS » jusqu'à la version 1.2. Au premier lancement d'Arbora, les préférences,
favoris, serveurs, disques SharePoint et associations « Ouvrir avec » sont repris.
L'ancien raccourci est remplacé, l'épingle du dock de GNOME aussi, et si l'ancienne
version était le gestionnaire par défaut, Arbora prend sa place. L'ancienne AppImage
(`RSE-FS-x86_64.AppImage`) peut ensuite être supprimée.

Ces fichiers sont compilés par GitHub (voir [Publier sur GitHub](#publier-sur-github)).

### AppImage pour Bluefin (ou toute distribution Linux)

Bluefin est un système immuable : on compile dans un conteneur distrobox, sans rien
installer sur le système de base. Dans le dossier du projet :

```
./bluefin-build.sh
```

Le script crée un conteneur Fedora, y installe gcc, Rust et les polices Carlito, Caladea
et Liberation, puis produit `Arbora-x86_64.AppImage`. Si vous avez déjà une distrobox
avec Rust, entrez-y et lancez directement `./build-appimage.sh`.

La compilation finale prend quelques minutes : le programme entier est optimisé d'un bloc
(voir [Performances](#performances)). Ensuite :

```
chmod +x Arbora-x86_64.AppImage
./Arbora-x86_64.AppImage
```

Au premier lancement, Arbora s'ajoute tout seul au menu des applications, avec son
icône. Si l'AppImage est déplacée, le raccourci suit au lancement suivant. N'utilisez
pas en plus Gear Lever ou AppImageLauncher : ils créeraient un second raccourci
« Arbora » avec une icône générique, et le dock pourrait rattacher la fenêtre au
mauvais. Si c'est déjà fait, supprimez leur fichier `.desktop` dans
`~/.local/share/applications` (pas l'AppImage) et gardez `arbora.desktop`.
L'AppImage n'a pas besoin de FUSE 2. Le conteneur se supprime avec
`distrobox rm fichiers-build`.

### Compiler soi-même

Il faut Rust 1.80 ou plus récent (https://rustup.rs).

```
cargo run --release                  # compile et lance
cargo run --release -- ~/Documents   # ouvre directement un dossier
cargo test                           # lance les tests
```

Sous Linux, la fenêtre demande quelques bibliothèques système. Sur Ubuntu ou Debian :

```
sudo apt install build-essential libxkbcommon-dev libwayland-dev libgl1-mesa-dev
```

**Windows, depuis Linux** (distrobox Fedora) : `./build-windows.sh`. Le script
installe au besoin le compilateur MinGW et la cible Rust pour Windows, puis produit
`dist/Arbora.exe`, avec l'icône de l'application. C'est un seul fichier, sans DLL :
copiez-le sur le PC Windows et lancez-le. Si Windows affiche un avertissement
SmartScreen (programme non signé), choisissez « Informations complémentaires », puis
« Exécuter quand même ».

**Windows, sur le PC lui-même** : installez Rust depuis https://rustup.rs (l'installateur propose les outils
Visual Studio nécessaires), puis `cargo build --release`. Le programme est
`target\release\fichiers.exe`, sans installation : copiez-le où vous voulez.

**macOS** : `cargo build --release`, puis `target/release/fichiers`.

## Utiliser

### La fenêtre

La disposition est celle de GNOME Fichiers. À gauche, les emplacements : dossier
personnel, Récents, Favoris, Documents, Téléchargements, Corbeille, signets, disques et
réseau. En haut, comme dans Nautilus, peu de boutons : précédent et suivant, le chemin
cliquable (Ctrl+L pour le saisir) avec son menu ⋮, la loupe de recherche (Ctrl+F), puis
le bouton de vue. Ce bouton passe de la liste à la grille ; la petite flèche collée à
lui ouvre le menu de la vue : liste, grille ou colonnes, panneau d'aperçu, taille des
icônes et tri. Au centre, les fichiers. À droite, l'aperçu (F9), qu'on peut masquer.

**Taille des icônes de la grille.** Ctrl+molette (ou pincement sur le pavé tactile),
Ctrl+plus et Ctrl+moins agrandissent ou réduisent les icônes, de 32 à 256 pixels, en dix
crans. Le menu de la vue (la flèche à côté du bouton de vue) a aussi une glissière avec
− et +. Ctrl+0 revient à la taille de GNOME (réglage de Nautilus). La taille choisie est
gardée d'une session à l'autre ; elle ne change pas Nautilus.

**Vue en colonnes.** Comme dans le Finder du Mac, chaque dossier ouvert s'affiche dans
une nouvelle colonne, à droite du précédent. On voit ainsi tout le chemin depuis le
dossier personnel : le dossier ouvert reste surligné dans sa colonne. Un clic sur un
dossier l'ouvre dans la colonne suivante. Un clic sur un fichier le sélectionne et
l'affiche dans l'aperçu. Au clavier, ↑ et ↓ changent d'élément, → entre dans le dossier
sélectionné, ← revient à la colonne précédente. Un clic dans le vide d'une colonne y
revient. On peut glisser un fichier sur un dossier de n'importe quelle colonne, ou dans
le vide d'une colonne pour le mettre dans ce dossier. Les colonnes de gauche sont lues
en arrière-plan : la fenêtre n'attend jamais, même sur un partage réseau.

**Trier sur plusieurs critères.** Les critères se cumulent : par exemple par type,
puis par date, puis par nom. Les éléments de même type sont alors rangés par date, et
ceux de même date par nom.

- En liste, un clic sur un en-tête de colonne trie selon ce seul critère (un second
  clic inverse l'ordre). Maj+clic ajoute la colonne comme critère suivant ; son rang
  s'affiche à côté de la flèche (« Date ▼2 »).
- Le menu de la vue (flèche de la barre d'outils) fonctionne de la même façon, avec
  Maj+clic pour ajouter.
- En grille et en colonnes, la case « Barre de tri » de ce menu affiche au-dessus des
  fichiers la chaîne complète : « Trier par [Type] ↑ puis [Date] ↓ ». Chaque critère se
  change dans sa liste, la flèche inverse le sens, ✕ le retire, + en ajoute un (jusqu'à
  quatre). Elle est masquée par défaut pour garder la fenêtre légère.

Date et Taille commencent par les plus récents et les plus gros. Le tri choisi est
gardé d'une séance à l'autre ; tant qu'aucun tri n'a été choisi, c'est celui de
Nautilus qui s'applique ; « Tri de GNOME Fichiers » (« Tri par défaut » sous Windows),
toujours présent dans le menu de la vue et coché quand il est actif, y revient après un
tri choisi dans Arbora.

GNOME Fichiers range les dossiers et les fichiers selon le même critère : triés par date,
les dossiers restent en tête mais eux aussi par date. Arbora propose en plus, dans le
même menu :

- « Dossiers toujours par nom » : les dossiers restent en tête, de A à Z, et seuls les
  fichiers suivent le tri choisi. Cette case place les dossiers en tête même si
  « Dossiers avant les fichiers » est décoché.
- « Dossiers par nom, fichiers récents en haut » : coche la case précédente et trie les
  fichiers par date, du plus récent au plus ancien, en un clic. Pratique pour un dossier
  de classe : les dossiers d'élèves dans l'ordre, les derniers fichiers rendus en haut.

Ce choix est gardé ; « Tri de GNOME Fichiers » l'enlève.

Le même menu choisit l'ordre des noms, sous « Ordre des noms » ; le choix est gardé :

- « Comme GNOME Fichiers » (par défaut sous Linux) : « photo2 » vient avant « photo10 »,
  les accents, les majuscules et la ponctuation ne départagent qu'en dernier
  (« _Modèles » et « @archives » se rangent avec les M et les A), les noms qui
  commencent par un nombre viennent avant les lettres, et « rapport.pdf » vient avant
  « rapport-2.pdf ».
- « Comme l'Explorateur Windows » (par défaut sous Windows) : les nombres aussi par leur
  valeur, mais les signes et les espaces viennent avant les chiffres, et les chiffres
  avant les lettres (« _brouillon » et « 2024 bilan » avant « avril ») ; le tiret et
  l'apostrophe sont ignorés (« co-op » avec « coop ») ; « rapport (2).pdf » vient avant
  « rapport.pdf ».

La recherche ignore aussi accents et majuscules : « ecole » trouve « École ».

### Recherche

Comme dans GNOME Fichiers, il suffit de taper au clavier dans la liste : le champ de
recherche s'ouvre avec les lettres tapées. L'espace seul reste l'aperçu rapide, et Échap
ferme la recherche. Ctrl+F (ou la loupe) ouvre aussi le champ de recherche. Trois boutons, à droite du champ,
choisissent où chercher ; le choix est retenu :

- **Ce dossier** : filtre la liste affichée, instantanément ;
- **Sous-dossiers** : le dossier affiché et tout son contenu ;
- **Partout** : les dossiers choisis dans les Préférences (le dossier personnel si la
  liste est vide).

Plusieurs mots doivent tous se trouver dans le nom. `#examens` ne garde que les éléments
qui portent une étiquette contenant « examens » ; avec une étiquette, Arbora répond
d'abord avec son index (immédiat), puis complète en parcourant les dossiers.

Pour « Sous-dossiers » et « Partout », la recherche part 200 ms après la dernière frappe
et tourne en arrière-plan : les résultats s'affichent au fur et à mesure, les plus
proches d'abord, avec leur nombre à droite du champ (le survol donne le nombre
d'éléments parcourus). En vue liste, la colonne « Emplacement » remplace « Type » :
« ./Cours/2024 » pour un sous-dossier, « ~/Documents » pour « Partout ». Le clic droit
sur un résultat propose « Ouvrir l'emplacement ». 5000 résultats au plus. Échap vide la
recherche et ramène au dossier de départ.

La recherche ne lit que les noms (et les étiquettes) : elle ne suit pas les liens,
saute les éléments cachés (sauf s'ils sont affichés), les dossiers techniques
(`node_modules`, `target`…) et les **dossiers ignorés** des Préférences : des noms
séparés par des virgules, avec ou sans leur numérotation (« Calibre » ignore
« 80. Calibre »).

### Aperçu

Le panneau de droite montre le fichier sélectionné. L'aperçu y prend toute la hauteur
disponible ; dessous, une ligne résume le type, la taille et la date, et le survol du
nom donne l'emplacement. « Détails », replié, donne le reste (taille exacte, date de
création, droits, emplacement). La touche Espace ouvre l'aperçu rapide en grand, et les
flèches passent d'un fichier à l'autre sans le fermer.

- Images (PNG, JPEG, GIF, WebP, BMP, TIFF, ICO, SVG), avec miniatures en vue grille.
- Texte et code source.
- Markdown (.md) : mis en forme, avec titres, gras, italique, listes, cases à cocher,
  tableaux, citations, blocs de code et liens cliquables. « Source » montre le texte
  brut ; le choix est gardé jusqu'à la fermeture d'Arbora.
- Word (.docx) : page blanche avec la mise en forme d'origine (titres, gras, couleurs,
  alignement, listes, tableaux, images, sauts de page).
- Excel (.xlsx) : grille avec en-têtes de lignes et de colonnes, cellules fusionnées,
  couleurs, bordures, formats de nombres suisses (1'234.50, dates jj.mm.aaaa), onglets
  des feuilles (Page ↑ / Page ↓).
- PDF : rendu des pages en pur Rust, boutons ◀ ▶ ou Page ↑ / Page ↓. Chaque page est
  dessinée à la taille exacte de l'écran : le texte reste net à 100 %, 125 % ou 200 %,
  dans le panneau comme dans l'aperçu rapide.
- LibreOffice :
  - Writer (.odt) : page blanche avec titres, gras, couleurs, alignement, listes
    numérotées ou à puces, tableaux, images et sauts de page ;
  - Calc (.ods) : grille comme pour Excel, avec les valeurs telles que LibreOffice les
    affiche, couleurs, bordures, cellules fusionnées et onglets des feuilles ;
  - Impress (.odp) : une page par diapositive, avec titres, listes et images.
- Anciens formats Office 97-2003 :
  - Word (.doc) : page avec le texte, les titres, l'alignement, les tableaux et les
    sauts de page (sans le gras, les couleurs ni les images) ;
  - Excel (.xls) : grille complète comme pour .xlsx (valeurs affichées à la suisse,
    dates, pourcentages, formules, couleurs, bordures, fusions, onglets).
- PowerPoint (.pptx) : texte extrait. CSV : en tableau.
- Archives ZIP : liste du contenu. Dossiers : nombre d'éléments et premiers noms.

### Créer des fichiers

Clic droit dans le vide, puis Nouveau dossier ou Nouveau document. Un clic sur Nouveau
document déplie la liste des types dans le menu même, sans cacher les autres commandes :
.txt, .md, .html, .csv, .json, .docx, .odt, .xlsx, .ods, .odp. On peut saisir un contenu de départ. Pour
les tableurs, chaque ligne devient une rangée et le point-virgule sépare les colonnes ;
les nombres comme 5,5 sont enregistrés comme de vrais nombres.

Les documents sont produits directement en Rust, sans LibreOffice. Ils s'ouvrent dans
Word, Excel, LibreOffice et OnlyOffice.

### Sélectionner et cliquer

- Clic : sélectionner. Ctrl+clic : ajouter ou retirer. Maj+clic : sélectionner une plage.
- Glisser dans le vide : tracer un rectangle de sélection. Avec Ctrl, il s'ajoute à la
  sélection. La vue défile seule quand on approche du bord.
- Tout l'espace vide répond, y compris entre les icônes : un clic gauche désélectionne,
  un clic droit ouvre le menu du dossier.
- Clic du milieu sur un dossier : l'ouvrir dans un nouvel onglet.

### Menus du clic droit

Ils reprennent ceux de GNOME Fichiers.

Dans le vide : Nouveau dossier, Nouveau document, Ouvrir avec…, Coller, Tout
sélectionner, Ouvrir dans le terminal, Propriétés. Le menu ⋮ de la barre du haut ajoute
Nouvel onglet et Annuler.

Sur un élément : Ouvrir avec (l'application par défaut est nommée), Ouvrir avec une
autre application, Ouvrir dans un nouvel onglet ou une nouvelle fenêtre, Couper, Copier,
Déplacer vers…,
Copier vers…, Dupliquer, Renommer, Compresser, Ajouter aux favoris, Ajouter aux signets,
Mettre à la corbeille, Propriétés. Dans la corbeille : Restaurer, Supprimer définitivement.

### Double clic et « Ouvrir avec »

Le double clic suit le délai choisi dans le système (réglages de la souris de GNOME ou
de Windows) : un double clic un peu lent n'est plus pris pour deux clics simples.

Un fichier s'ouvre avec la même application que dans GNOME Fichiers ou l'Explorateur.
Arbora vérifie que l'application a bien démarré. Si aucune application n'est prévue
pour ce type de fichier, ou si elle ne démarre pas, la boîte « Ouvrir avec » s'ouvre
d'elle-même et dit pourquoi. Quand aucune application n'était prévue, la case
« Toujours utiliser pour ce type de fichier » est déjà cochée : le choix vaudra pour
les double clics suivants. Décochez-la pour ouvrir cette fois seulement.

Dans « Ouvrir avec », l'application utilisée aujourd'hui est marquée « par défaut ».
Sous Linux, « Autres applications » liste toutes les applications installées, et
« Autre commande… » accepte n'importe quelle commande (`libreoffice --writer`, un
script…) : le fichier est ajouté à la fin, sauf si la commande contient déjà `%f`.
Arbora crée pour elle un raccourci personnel dans `~/.local/share/applications`, qu'on
peut garder comme application par défaut. Sous Windows, « Afficher toutes les
applications » ajoute tous les programmes connus du registre.

**Noms en double.** Quand on colle, glisse ou déplace un élément vers un dossier qui
contient déjà un élément du même nom, Arbora demande quoi faire, comme Nautilus :

- Remplacer : l'élément existant part à la corbeille, le nouveau prend sa place ;
- Fusionner (deux dossiers) : le contenu est ajouté au dossier existant, les fichiers
  du même nom sont remplacés ;
- Garder les deux : la copie prend le nom proposé, « rapport (2).docx » par exemple,
  qu'on peut modifier dans la boîte ;
- Ignorer : cet élément n'est pas copié, les autres le sont ;
- Annuler : rien n'est copié.

La boîte indique la taille et la date des deux éléments. Avec plusieurs conflits, la
case « Appliquer aux … conflits » règle tous les suivants de la même façon. Coller un
fichier dans son propre dossier ne pose pas de question : la copie s'appelle « nom (2) ».
Après un remplacement ou une fusion, Ctrl+Z n'annule pas l'opération, pour ne pas
toucher à ce qui était déjà là ; l'élément remplacé reste récupérable dans la corbeille.

Dans la barre latérale, chaque emplacement propose Ouvrir, Ouvrir dans un nouvel onglet
et Ouvrir dans une nouvelle fenêtre, puis selon le cas :

- Corbeille : Paramètres de la corbeille (Paramètres de GNOME), Vider la corbeille…,
  Propriétés ;
- signets : Retirer des signets, Renommer, Propriétés. Les changements s'appliquent
  aussi aux signets de Nautilus ;
- partages réseau : Déconnecter, Propriétés ;
- dossier personnel et disques : Propriétés.

Les applications proposées sont lues dans les mêmes fichiers que GNOME (raccourcis
.desktop, mimeapps.list), Flatpak compris. « Toujours utiliser pour ce type de fichier »
modifie le même réglage que GNOME. Le terminal est celui de
`~/.config/xdg-terminals.list`, sinon le premier trouvé (Ghostty, Ptyxis, Console…).


### Éditeur de texte

Arbora a son propre éditeur de texte, pour les notes, le Markdown, le code et les
fichiers de configuration. Clic droit sur un fichier texte, puis « Modifier dans
Arbora ». Pour que le double clic l'utilise, choisissez « Éditeur d'Arbora » dans
Préférences, Fichiers texte, ou dans « Ouvrir avec » avec la case « Toujours utiliser »
cochée. Choisir une autre application avec cette case revient à l'application du
système.

- Enregistrer : Ctrl+S. « Enregistrer sous… » donne un nouveau nom dans le même dossier.
- Encodage à l'enregistrement : UTF-8, UTF-8 avec BOM, UTF-16 LE ou BE, ISO-8859-1,
  Windows-1252. À l'ouverture, Arbora reconnaît l'encodage du fichier (y compris les
  anciens fichiers Windows avec des accents) et le garde. Si un caractère n'existe pas
  dans l'encodage choisi, Arbora prévient avant d'enregistrer et propose l'UTF-8.
- Fins de ligne : LF (Linux, Mac), CRLF (Windows) ou CR, reconnues elles aussi.
- Rechercher et remplacer : Ctrl+F, Entrée pour l'occurrence suivante, Maj+Entrée pour
  la précédente, avec ou sans respect des majuscules.
- Retour à la ligne automatique, ligne et colonne du curseur en bas.
- Un fichier modifié par un autre programme est rechargé ; si vous avez aussi des
  changements, Arbora demande lequel garder. Fermer la fenêtre ou Arbora avec des
  changements non enregistrés demande aussi.

Le fichier est réécrit sur place : il garde ses étiquettes et ses droits. Les fichiers
de plus de 2 Mo et les fichiers binaires restent pour les applications du système.

L'éditeur affiche les numéros de ligne (la ligne du curseur ressort) ; un bouton les
masque. En bas, la ligne et la colonne, l'encodage, les fins de ligne, le nombre de
caractères et de lignes, et « Modifié » tant que le document n'est pas enregistré.

Pour le Markdown, quatre boutons groupés choisissent l'affichage : Texte, Côte à côte
(texte à gauche, aperçu à droite), Aperçu (lecture seule, sur toute la largeur) et Aide
Markdown. Le texte a le fond d'un champ de saisie, l'aperçu et l'aide celui d'une
page ; on déplace la séparation entre les deux en la tirant. Une barre propose Titre, Sous-titre, Gras, Italique, Lien, Liste,
Numéros, Case, Citation, Code et Tableau. Chaque bouton s'applique au texte
sélectionné, et un deuxième clic enlève la mise en forme. Sans sélection, il insère un
exemple déjà sélectionné, prêt à être remplacé. Raccourcis : Ctrl+B (gras), Ctrl+I
(italique), Ctrl+K (lien). L'aperçu suit la frappe en direct, et l'aide liste toute la
syntaxe avec un exemple : un clic sur une ligne l'applique au texte.
### Copier, couper, confirmer

Un élément copié (Ctrl+C) reçoit une pastille de copie sur son icône. Un élément coupé
(Ctrl+X) apparaît pâli, avec une pastille à ciseaux. La pastille reste jusqu'au collage,
jusqu'à une nouvelle copie ou jusqu'à Échap, qui annule la copie ou la coupe sans
toucher au fichier. Coller dans le même dossier crée directement « nom (2) » après
Ctrl+C, et ne fait rien après Ctrl+X : le fichier y est déjà.

Les questions (supprimer définitivement, vider la corbeille, renommer, compresser)
s'affichent comme dans GNOME : la fenêtre s'assombrit et une carte apparaît au centre,
avec des boutons sur toute la largeur. Le bouton d'une action irréversible est rouge.
Échap annule, Entrée valide quand l'action n'est pas irréversible.

### Archives

**Extraire.** Un double clic sur une archive (.zip, .tar, .tar.gz, .tar.xz, .tar.bz2,
.tar.zst, .7z, .rar, ou un fichier .gz seul) demande s'il faut l'extraire ou l'ouvrir.
Ce choix peut devenir automatique dans les Préférences. Le clic droit propose :

- Extraire ici : comme Nautilus, un seul élément est placé à côté de l'archive ; s'il
  y en a plusieurs, ils sont regroupés dans un dossier au nom de l'archive ;
- Extraire dans « nom » : toujours dans un dossier au nom de l'archive ;
- Extraire vers… : dans un dossier à choisir.

Rien n'est jamais écrasé : si le nom existe déjà, l'extraction devient « nom (2) ».

**Compresser.** Le clic droit, puis Compresser, propose directement les formats avec
le nom déjà choisi (« rapport.zip », « rapport.tar.gz »…). « Autre nom ou format… »
ouvre une fenêtre où l'on choisit les deux.

| Format | Particularité | Demande |
|---|---|---|
| .zip | s'ouvre partout, Windows et Mac compris | rien (pur Rust) |
| .tar.gz | courant sous Linux, rapide | tar |
| .tar.xz | plus petit, plus lent | tar et xz |
| .tar.zst | petit et très rapide | tar et zstd |
| .7z | très petit | 7-Zip |

Seuls les formats utilisables sur la machine sont proposés. Pour extraire un .7z ou un
.rar sous Linux, il faut 7-Zip (`brew install sevenzip`). Compressions et extractions
se font en arrière-plan, avec leur avancement dans la bulle en bas à gauche, et
s'annulent avec Ctrl+Z (l'élément créé va à la corbeille).

### Glisser-déposer

On glisse des éléments sur un dossier de la vue, sur un emplacement de la barre latérale
ou sur un onglet. Sur le même disque, ils sont déplacés ; vers un autre disque, copiés.
Ctrl force la copie. Déposer sur la Corbeille met à la corbeille. Échap annule le geste.
Les fichiers glissés depuis une autre application sont copiés dans le dossier affiché.

Sous Windows, on peut aussi glisser des éléments hors de la fenêtre d'Arbora : vers
SharePoint ou OneDrive dans le navigateur, une pièce jointe d'Outlook, Teams ou
l'Explorateur, comme depuis l'Explorateur. Dès que le pointeur quitte la fenêtre,
Windows prend le relais ; les fichiers sont toujours copiés, jamais déplacés. Sous Linux,
ce n'est pas encore possible : pour envoyer des fichiers sur SharePoint, glissez-les sur
le disque SharePoint de la barre latérale.

### Mise à jour automatique

Quand un fichier est créé, supprimé ou renommé dans le dossier affiché par une autre
application (un téléchargement qui se termine, par exemple), la vue se met à jour
seule en moins d'une seconde, sans perdre la sélection ni la position de défilement.

### Copies, onglets, annulation

Les copies et les déplacements se font en arrière-plan : la fenêtre reste utilisable.
Une bulle en bas à gauche montre la progression, avec un bouton Annuler. Les fichiers
déjà copiés sont gardés, celui qui était en cours est retiré.

Chaque onglet garde son dossier, son historique et sa sélection. Pour en ouvrir un :
bouton « Nouvel onglet » de la barre d'outils, Ctrl+T, + au bout de la barre
d'onglets, clic du milieu sur un dossier, ou « Ouvrir dans un nouvel onglet » au clic
droit. La barre d'onglets apparaît dès le deuxième onglet :

- clic : changer d'onglet ; Alt+1 à Alt+9 : aller directement à l'onglet n ;
- glisser un onglet : changer sa place ;
- clic du milieu ou ✕ : fermer ; Ctrl+Maj+T rouvre le dernier onglet fermé ;
- clic droit : Nouvel onglet, Dupliquer l'onglet, Fermer les autres onglets, Fermer ;
- déposer des fichiers sur un onglet : les déplacer dans son dossier.

Avec la préférence « Au démarrage, ouvrir le dernier dossier », les onglets de la
séance précédente sont rouverts dans le même ordre.

Ctrl+Z annule la dernière opération : renommage, déplacement, copie (les copies vont à
la corbeille, rien n'est effacé), mise à la corbeille, création. Les 30 dernières
opérations sont gardées.

### Préférences

Menu ☰ de la barre latérale, puis Préférences (ou Ctrl+,). Les changements
s'appliquent tout de suite.

- **Général** : langue de l'interface (celle du système par défaut), terminal utilisé par « Ouvrir dans le terminal », dossier ouvert au
  démarrage (dossier personnel ou dernier dossier), action du double clic sur une
  archive (demander, extraire, ouvrir), panneau d'aperçu à l'ouverture,
  largeur de l'aperçu en % de la fenêtre (de 15 à 70 %), confirmation avant la mise
  à la corbeille. La largeur se règle aussi en tirant sur le bord gauche du panneau :
  le nouveau pourcentage est gardé.
- **Affichage** : vue par défaut (grille, liste ou colonnes), clic simple ou double, dates simples ou détaillées,
  dossiers avant les fichiers, fichiers cachés, entrée « Supprimer définitivement ».
  Sous GNOME, ces réglages sont ceux de Nautilus : les changer ici les change aussi
  dans Nautilus.
- **Performances** : miniatures (toujours, fichiers locaux, jamais), nombre
  d'éléments des dossiers, mise à jour automatique, vitesse de la molette.

Pour le terminal, la liste montre ceux qui sont installés, y compris par Homebrew,
Flatpak ou dans `~/.local/bin`. Sous Windows : Terminal Windows, PowerShell, invite de
commandes. « Commande personnalisée » accepte n'importe quelle commande ; `%d` y est
remplacé par le dossier, par exemple :

```
flatpak run com.mitchellh.ghostty --working-directory=%d
```

Le bouton Essayer ouvre le terminal choisi dans le dossier personnel.

Les préférences sont enregistrées dans `~/.config/fichiers/preferences` (Windows :
`%APPDATA%\fichiers\preferences`), un fichier texte qu'on peut aussi modifier à la main.

### Favoris et réseau

**Favoris** : clic droit puis « Ajouter aux favoris ». La liste est propre à Arbora
(`~/.local/share/arbora/favoris`), car Nautilus garde les siens dans une base privée.
Les favoris suivent les renommages et déplacements faits dans Arbora.

**Réseau** : la vue Réseau montre les partages connectés, les serveurs enregistrés et
les ordinateurs du réseau local. « Nouvelle connexion… » ouvre une fenêtre où l'on
choisit :

- le protocole : partage Windows (SMB), SSH (SFTP), FTP, FTP sécurisé, WebDAV, WebDAV
  sécurisé (HTTPS), NFS, Apple (AFP) ;
- le serveur (nom ou adresse IP), le port s'il n'est pas l'habituel, le partage ou le
  dossier, un nom affiché ;
- l'utilisateur, le domaine (SMB) et le mot de passe, ou une connexion anonyme.

L'adresse construite s'affiche en bas de la fenêtre. Le serveur peut être enregistré
dans la vue Réseau (sans le mot de passe, dans `~/.config/arbora/serveurs`), et le
mot de passe gardé dans le trousseau du système (GNOME Keyring, KWallet) s'il est
disponible. Il est alors utilisé directement à la connexion suivante. Le clic droit sur
un serveur enregistré propose Se connecter, Modifier la connexion et Retirer de la
liste ; sur un ordinateur découvert, Se connecter avec des identifiants.

Sous Linux, les connexions passent par l'outil `gio` de GNOME : ce sont les mêmes que
dans Nautilus. Sous Windows, seuls les partages SMB sont pris en charge (`net use`) ;
ils s'ouvrent par leur chemin `\\serveur\partage`.

### Étiquettes

Une étiquette range un fichier ou un dossier par thème, où qu'il se trouve. Clic droit,
puis « Étiquettes… » : on coche les étiquettes voulues, ou on en crée une avec sa
couleur parmi seize, sur deux rangées. Les huit de la première rangée sont aussi
reconnues par le Finder (Mac) et Dolphin (KDE) ; celles de la deuxième rangée sont
reconnues uniquement dans Arbora (ailleurs, l'étiquette reste, sans sa couleur). Pour un dossier, la case « Appliquer aussi au contenu des dossiers » étiquette
en plus tout ce qu'il contient, sous-dossiers compris (éléments cachés exclus, 50 000
au plus) : les étiquettes cochées sont ajoutées, celles qu'on a décochées sont retirées,
les autres étiquettes du contenu ne changent pas. Le travail se fait en arrière-plan,
avec progression et Annuler, et Ctrl+Z remet tout comme avant. Avec plusieurs éléments sélectionnés, une case à moitié cochée signifie que
certains seulement ont l'étiquette ; on peut la laisser ainsi. Un nom comme
« Cours/1re année » range l'étiquette sous « Cours » : cliquer sur « Cours » montre
aussi tout ce qui est étiqueté « Cours/1re année ».

Les étiquettes apparaissent dans la barre latérale, regroupées par facette : la partie
du nom avant « / » (« Type/Facture » va dans le groupe « Type »). Le statut vient en
premier, dans l'ordre du travail, puis les autres groupes par ordre alphabétique, puis
les étiquettes sans facette. Un clic sur le titre d'un groupe le replie ou le déplie,
et Arbora s'en souvient ; pendant un glisser-déposer, tous les groupes s'ouvrent. Un
clic sur une étiquette montre tout ce qui la porte, dans tous les dossiers ;
« Sans filtre », en tête de la liste, ramène au dossier ouvert avant. Déposer des fichiers sur une étiquette les
étiquette sans les déplacer. Le clic droit sur une étiquette change sa couleur, la
renomme, la masque ou la supprime. Sur les icônes, des pastilles de couleur montrent les étiquettes
(trois au plus). Dans la recherche, `#examens` ne garde que les éléments étiquetés
ainsi, et `#examens 2026` cherche en plus « 2026 » dans le nom.

Où sont-elles enregistrées ? Avec le fichier lui-même, pour qu'elles le suivent :

- sous Linux, dans l'attribut étendu `user.xdg.tags`, celui de Dolphin (KDE). Les
  étiquettes posées dans Dolphin apparaissent dans Arbora, et inversement ;
- sous Windows, dans un flux NTFS du même nom, avec le même contenu.

Sur un support qui ne garde pas ces informations (clé USB en FAT ou exFAT, disque
SharePoint, macOS pour l'instant), elles restent dans l'index d'Arbora
(`~/.local/share/arbora/etiquettes`) : elles sont alors personnelles et rien n'est
écrit sur le disque partagé. Cet index retient aussi les éléments étiquetés déjà
ouverts dans Arbora, ce qui rend la vue par étiquette immédiate. Un fichier étiqueté
par un autre programme dans un dossier jamais ouvert n'y apparaît qu'une fois ce
dossier ouvert dans Arbora.

**Étiquettes de statut.** Au premier démarrage, Arbora crée cinq étiquettes de
couleur qui disent où en est un document : Statut/À traiter (rouge), Statut/En
attente (orange), Statut/Fait (vert), Statut/À conserver (bleu) et Statut/Archivé
(gris). On peut les renommer, en changer la couleur ou les supprimer : elles ne
reviennent pas. Garder la couleur pour le statut, et laisser les autres étiquettes
sans couleur, rend les pastilles lisibles d'un coup d'œil.

**Fichier de règles.** Pour définir tout un vocabulaire d'un coup, on écrit un fichier
texte `~/.config/arbora/etiquettes-regles` (sous Windows `%APPDATA%\arbora\etiquettes-regles`).
Chaque bloc `[Nom]` crée une étiquette, avec sa couleur de départ et des mots-clés
qui serviront à suggérer l'étiquette. Le modèle commenté se trouve dans
`docs/etiquettes-regles.exemple`. Le fichier est lu au démarrage ; il reste sur
l'ordinateur et ne fait pas partie du projet.

**Suggérer des étiquettes.** Clic droit sur des fichiers ou un dossier, puis
« Suggérer des étiquettes… » ; ou clic droit dans le vide d'un dossier, puis
« Suggérer des étiquettes pour ce dossier… » (sous-dossiers compris, 5000 fichiers au
plus). Arbora compare chaque fichier au fichier de règles :

- **dossiers** : le fichier est dans un dossier de ce nom (la numérotation « 01.02. »
  est ignorée) ;
- **mots** : le mot est dans le nom du fichier ou dans le texte du document (texte,
  Word, Excel, PowerPoint, LibreOffice ; PDF si `pdftotext` est installé, paquet
  poppler-utils). Majuscules et accents ne comptent pas, sauf pour les sigles écrits
  en majuscules dans les règles (« PV », « IBAN ») : « pv » dans une phrase ne les
  déclenche pas.

L'analyse tourne en arrière-plan, avec une barre de progression et un bouton Annuler.
Une fenêtre montre ensuite chaque fichier avec ses étiquettes proposées ; le survol
d'une case dit pourquoi. Sont cochées d'avance toutes les suggestions, sauf dans la
facette « Type », où seule la plus probable l'est (un document n'a qu'un type).
« Appliquer » pose les étiquettes cochées, Ctrl+Z les retire. Les étiquettes déjà
posées ou masquées ne sont pas reproposées.

**Gérer les étiquettes** (menu principal, clic droit sur une étiquette, ou Préférences) liste toutes
les étiquettes avec le nombre d'éléments connus. Pour chacune :

- **Renommer ou fusionner** : si le nouveau nom existe déjà, les deux étiquettes n'en
  font plus qu'une. Les sous-étiquettes suivent (« Cours/1re » devient « École/1re »).
- **Supprimer** : l'étiquette est retirée des éléments, qui ne changent pas autrement.
- **Masquer** : l'étiquette disparaît de la barre latérale, du dialogue et des
  pastilles, mais reste sur les fichiers (pratique pour celles posées par Dolphin).
  La poser de nouveau sur un élément, par le clic droit, la rend visible.

Avant de renommer ou de supprimer, Arbora montre les éléments trouvés dans son index.
« Chercher » parcourt en plus les dossiers de la liste (« Ajouter le dossier affiché »),
pour trouver les fichiers jamais ouverts dans Arbora ; la liste est retenue. On peut
décocher des éléments. Le travail se fait en arrière-plan, avec une barre de progression
et un bouton Annuler, et **Ctrl+Z** remet les étiquettes d'avant sur les mêmes éléments.
Les étiquettes gardées dans l'index (clé USB, SharePoint) changent même si le disque
n'est pas branché.

**Exporter et importer.** Dans « Gérer les étiquettes », « Exporter les étiquettes »
écrit dans le dossier affiché un fichier `arbora-etiquettes-AAAA-MM-JJ.txt` : la liste
des étiquettes avec leurs couleurs, les étiquettes masquées et chaque élément étiqueté
connu d'Arbora. Les chemins sous le dossier personnel sont notés « ~/… », pour
retrouver les fichiers sur un autre ordinateur même si le nom d'utilisateur change.
Pour importer, clic droit sur ce fichier, puis « Importer ces étiquettes ». L'import
ajoute les étiquettes sans en retirer aucune, compte les fichiers introuvables, et
Ctrl+Z l'annule. Le fichier contient des données personnelles (noms de fichiers et
étiquettes) : à garder pour soi.

Les étiquettes suivent les copies, déplacements et renommages faits dans Arbora. Un
programme qui enregistre un fichier en le remplaçant par un nouveau peut les effacer ;
un service de synchronisation (kDrive, Dropbox…) ne les transmet en général pas.

### Disques SharePoint (Microsoft 365)

Un site SharePoint de l'école s'ouvre comme un dossier ordinaire, en lecture et en
écriture : on enregistre directement depuis LibreOffice ou un éditeur, sans passer par
le navigateur. C'est l'ancienne application « Disques SharePoint », intégrée à Arbora
(Linux seulement pour l'instant).

Il faut rclone, une seule fois : `brew install rclone` dans un terminal Bluefin.

1. Vue Réseau, bouton « SharePoint… ».
2. Donner un nom au disque et coller l'adresse du site copiée depuis le navigateur.
   Une adresse longue (dossier, bibliothèque, page) convient : la ligne verte montre le
   site retenu, sous-sites compris.
3. « Se connecter » : la page Microsoft s'ouvre dans le navigateur, on se connecte
   avec son compte habituel. Si le site a plusieurs bibliothèques de documents,
   Arbora demande laquelle monter.
4. Le disque est monté dans `~/SharePoint/<nom>` et s'ouvre.

Les disques apparaissent dans la vue Réseau et dans la barre latérale, montés ou non :
un clic sur un disque non monté le monte, puis l'ouvre. Clic droit : Démonter,
Modifier, Monter à l'ouverture de session, Supprimer le disque. Si des fichiers sont
encore ouverts, le démontage est refusé et Arbora propose de le forcer.

Les disques de l'ancienne application sont repris au premier lancement, avec leurs
connexions. On peut ensuite désinstaller « Disques SharePoint ». Pour monter ou
démonter sans fenêtre :

```
./Arbora-x86_64.AppImage --mount-sharepoint     les disques « automatiques »
./Arbora-x86_64.AppImage --unmount-sharepoint   tous les disques
```

Les fichiers passent par un cache local (5 Go au plus) et partent sur SharePoint
quelques secondes après l'enregistrement. Les changements des collègues apparaissent
en une minute environ. Deux personnes qui modifient le même fichier en même temps ne
sont pas protégées comme dans Office en ligne : la dernière sauvegarde gagne.

Si la page Microsoft affiche « Approbation de l'administrateur requise », l'école
bloque rclone. Le service informatique peut l'autoriser, ou fournir une application
Azure dont on saisit l'ID client, le secret et l'ID du tenant dans « Options avancées ».

Réglages : `~/.config/arbora/sharepoint`. Connexions : `~/.config/rclone/rclone.conf`.
Journaux de montage : `~/.cache/arbora/sharepoint-<connexion>.log`.

### Coffres Cryptomator

Un coffre Cryptomator est un dossier chiffré, par exemple dans kDrive ou SharePoint.
Arbora l'ouvre directement, sous Linux et sous Windows : un double clic sur le dossier
du coffre (celui qui contient `vault.cryptomator`) demande le mot de passe, puis affiche
le contenu déchiffré. Le coffre ouvert apparaît dans la barre latérale avec un cadenas :
un clic sur le cadenas le verrouille. Fermer Arbora verrouille aussi les coffres ouverts
dans cette fenêtre : enregistrez vos documents avant.

Arbora ne chiffre rien lui-même : il passe par Cryptomator CLI, l'outil en ligne de
commande officiel de Cryptomator. S'il est déjà sur l'ordinateur (dossier ci-dessous ou
PATH), Arbora l'utilise et ne télécharge rien. Sinon, la première fois qu'on ouvre un
coffre, Arbora explique ce qui manque et demande l'accord : « Télécharger et installer »
ou « Non merci ». Avec l'accord, il télécharge la dernière version depuis la page
officielle de Cryptomator sur GitHub (environ 45 Mo) et la place dans le dossier
personnel, sans droits d'administrateur :

- Linux : `~/.local/opt/cryptomator-cli`. Il faut FUSE (paquet `fuse3`, déjà présent sur
  Fedora, Bluefin et Ubuntu).
- Windows : `%LOCALAPPDATA%\Programs\cryptomator-cli`. Arbora installe aussi WinFsp
  avec winget s'il manque ; Windows demande alors l'autorisation. Sans winget, WinFsp
  s'installe depuis https://winfsp.dev/rel/.

Pour une nouvelle version de Cryptomator CLI, il suffit de supprimer ce dossier : Arbora
reproposera l'installation. Une installation faite à la main au même endroit, ou dans le
PATH, est aussi reconnue.

Le mot de passe est transmis à Cryptomator CLI par son entrée standard : il n'apparaît
pas dans la liste des processus et n'est jamais enregistré. Le contenu déchiffré est
monté dans `~/.local/share/arbora/coffres/<nom du coffre>` sous Linux, et dans
`%LOCALAPPDATA%\arbora\coffres\<nom du coffre>` sous Windows. Seuls les coffres au format
actuel (Cryptomator 1.6 et suivants) s'ouvrent ; un coffre plus ancien doit être ouvert
une fois avec l'application Cryptomator, qui le met à jour.

## Raccourcis

| Touche | Action |
|---|---|
| Espace | Aperçu rapide |
| Entrée / double-clic | Ouvrir |
| F2 | Renommer |
| Suppr | Mettre à la corbeille |
| Maj+Suppr | Supprimer définitivement |
| Ctrl+C, Ctrl+X, Ctrl+V | Copier, couper, coller |
| Ctrl+Z | Annuler la dernière opération |
| Ctrl+A | Tout sélectionner |
| Ctrl+N / Ctrl+Maj+N | Nouveau fichier / nouveau dossier |
| Ctrl+T / Ctrl+W | Nouvel onglet / fermer l'onglet |
| Ctrl+Maj+T | Rouvrir le dernier onglet fermé |
| Alt+1 … Alt+9 | Aller à l'onglet 1 à 9 |
| Ctrl+Tab, Ctrl+Page ↑/↓ | Onglet suivant / précédent |
| Ctrl+H | Fichiers cachés |
| Ctrl+L | Saisir un chemin |
| Ctrl+F | Rechercher (dans le dossier, les sous-dossiers ou partout) |
| Une lettre | Ouvrir la recherche avec cette lettre |
| Ctrl+D | Ajouter le dossier aux signets |
| Ctrl+1, Ctrl+2, Ctrl+3 | Vue en liste, en grille, en colonnes |
| Ctrl+plus, Ctrl+moins, Ctrl+molette | Icônes de la grille plus grandes, plus petites |
| Ctrl+0 | Icônes de la grille à la taille de GNOME |
| ← → (vue en colonnes) | Colonne précédente, entrer dans le dossier |
| Alt+Entrée | Propriétés |
| F9 | Afficher ou masquer l'aperçu |
| F5 | Actualiser |
| Ctrl+, | Préférences |
| Page ↑ / Page ↓ | Page précédente / suivante (PDF, feuilles Excel) |
| Alt+← / Alt+→ / Alt+↑ | Précédent, suivant, dossier parent |
| Retour arrière | Précédent |
| Échap | Fermer l'aperçu, annuler une copie (Ctrl+C, Ctrl+X) ou un glisser-déposer, désélectionner |

## Langues

Arbora parle français, anglais, allemand et italien. Au démarrage, il prend la langue
du système :

- sous Linux, la variable `LANGUAGE` de GNOME (« fr_CH:fr:en »), puis `LC_ALL`,
  `LC_MESSAGES` et `LANG` ;
- sous Windows et macOS, la langue choisie dans les réglages régionaux de la session.

Une autre langue que ces quatre donne l'anglais. Le suisse allemand prend l'allemand,
écrit à la suisse (« ss » à la place de « ß »).

Dans Préférences → Général → Langue, on peut imposer une langue. Le changement
s'applique tout de suite, sans redémarrer. Les dates suivent aussi la langue (« 3 nov. »,
« Nov 3 », « 3. Nov. », « 3 nov ») ; le format détaillé reste 03.11.2026, sauf en
anglais (2026-11-03).

Pour tester une langue sans changer de réglage : `LANGUAGE=de ./Arbora-x86_64.AppImage`.

## Intégration au système

### Remplacer Nautilus (Linux)

Menu ⋮ puis « Définir comme gestionnaire de fichiers par défaut ». Arbora ouvre alors
les dossiers demandés par les autres applications et répond à « Afficher dans le
dossier » des navigateurs (service D-Bus org.freedesktop.FileManager1). Le réglage ne
concerne que votre compte et ne touche pas au système, ce qui convient à Bluefin.

Pour revenir en arrière : menu ⋮ puis « Rendre la main à Nautilus » (ou Dolphin sous KDE).
Si Nautilus tourne déjà en arrière-plan, il garde « Afficher dans le dossier » jusqu'à
la prochaine ouverture de session.

### Réglages de GNOME suivis

Sous GNOME, Arbora lit les réglages de Nautilus avec `gsettings` et les suit en direct.
Un changement (mode sombre, couleur d'accent, police…) s'applique immédiatement : GNOME
prévient Arbora par `dconf watch`, sans interrogation répétée. Réglages suivis :

- apparence : mode sombre, couleur d'accent, thème d'icônes, police, mise à l'échelle
  du texte, format 12 h ou 24 h ;
- fenêtre : position et ordre des boutons réduire, agrandir, fermer ;
- fichiers cachés et dossiers avant les fichiers, communs avec Nautilus : les changer
  dans Arbora les change aussi dans Nautilus ;
- préférences de Nautilus : vue par défaut, tri par défaut, clic simple ou double,
  format de date, taille des icônes, miniatures, nombre d'éléments des dossiers,
  « Supprimer définitivement » ;
- confidentialité : « Récents » disparaît si l'historique des fichiers est désactivé.

La barre latérale montre les signets GTK (`~/.config/gtk-3.0/bookmarks`), les mêmes que
dans Nautilus. Les miniatures vont dans le cache commun `~/.cache/thumbnails` : celles de
Nautilus sont réutilisées et celles d'Arbora servent aussi à Nautilus. La corbeille
suit la norme freedesktop, elle est donc partagée avec GNOME Fichiers.

### L'aperçu rapide

Espace ouvre une grande fenêtre d'aperçu, comme celle de GNOME (Sushi). Les images y
sont montrées à leur taille réelle tant qu'elles tiennent, un pixel de l'image pour un
pixel de l'écran, même avec une mise à l'échelle de 125 % ou 150 %. Les grandes photos
sont réduites proprement. Les pages PDF sont dessinées à la taille affichée. ↑ et ↓
passent au fichier suivant, Page ↑ et Page ↓ changent de page, Espace ou Échap ferme.

### Windows et macOS

Sous Windows, la suppression utilise la Corbeille de Windows et les disques C:, D:…
apparaissent dans la barre latérale, avec les dossiers synchronisés que l'Explorateur
montre dans son volet de gauche : kDrive, OneDrive, Nextcloud, Dropbox… Sous macOS, la
corbeille du Finder est utilisée.

« Ouvrir avec une autre application » affiche sous Windows la liste des programmes que
Windows propose pour ce type de fichier, plus Bloc-notes, Paint et Edge. « Parcourir… »
permet de choisir n'importe quel programme (.exe). Si la case « Toujours utiliser dans
Arbora pour ce type de fichier » est cochée, le double-clic sur un fichier de ce type
lance ce programme, et le menu affiche « Ouvrir avec » suivi de son nom. Choisir
« Application par défaut de Windows » avec la case cochée annule ce choix.

Le choix vaut dans Arbora seulement : depuis Windows 10, aucun programme n'a le droit
de changer l'application par défaut du système. Pour l'Explorateur, passez par
« Autres applications de Windows… » (la boîte de Windows) ou les Paramètres de Windows.
Les choix sont enregistrés dans `%APPDATA%\arbora\associations`, un fichier texte
qu'on peut aussi modifier à la main.

## Apparence

Le style s'adapte au système détecté au démarrage.

| Système | Style | Mode sombre et accent lus dans | Icônes | Police |
|---|---|---|---|---|
| GNOME (Bluefin, Fedora, Ubuntu) | Adwaita | portail freedesktop (D-Bus) | thème choisi dans GNOME | Adwaita Sans, Cantarell |
| KDE Plasma | Breeze | `~/.config/kdeglobals` | thème de Plasma | police de Plasma |
| Windows 10 et 11 | Windows 11 | registre | Segoe Fluent Icons, icônes de fichiers intégrées | Segoe UI Variable |
| macOS | Finder | `defaults` | icônes de fichiers intégrées | San Francisco |

Sous GNOME, la fenêtre a des coins arrondis et un fin contour, comme les fenêtres GTK.
Les icônes sont redessinées à la taille exacte de l'écran, donc nettes sur un écran 2×.

Sous Windows 11, Arbora reprend les codes de l'Explorateur :
- dossiers jaunes ;
- fichiers représentés par une page avec une pastille de couleur et l'extension (bleu
  pour les textes, vert pour les tableurs, rouge pour les PDF…) ;
- sélection teintée de la couleur d'accent, coins arrondis de 4 pixels ;
- barre latérale avec des icônes colorées et un trait d'accent à gauche de
  l'emplacement choisi.

Ces icônes intégrées servent aussi sous macOS et sur un Linux sans thème d'icônes.

Les fichiers cachés (Ctrl+H) apparaissent atténués, avec une teinte gris bleu, comme
dans Nautilus. Sous Windows, cela concerne aussi les fichiers qui ont l'attribut
« caché ».

En vue grille, seuls l'icône et le nom d'un élément réagissent à la souris. L'espace
autour, même entre deux éléments proches, reste du vide : un clic droit y ouvre le menu
du dossier, et un glisser y trace un rectangle de sélection.

## Performances

L'application est construite pour rester fluide avec de très gros dossiers.

- **Vues virtualisées** : seuls les éléments visibles sont créés et dessinés. Un dossier
  de 50 000 fichiers coûte autant à afficher qu'un dossier de 50.
- **Rien de lent dans la fenêtre** : lecture des dossiers lents, aperçus, miniatures,
  comptage des sous-dossiers, copies, calcul des tailles, recherche des applications et
  connexions réseau se font dans des fils séparés.
- **Démarrage en parallèle** : polices, thème d'icônes et réglages du système se
  préparent pendant que la fenêtre se crée. La première image a déjà les bonnes icônes
  et les bonnes couleurs.
- **Demandes regroupées** : quand on parcourt les fichiers avec les flèches, seuls le
  dernier aperçu et la dernière recherche d'applications sont calculés.
- **Réglages et dossiers suivis sans effort** : les réglages de GNOME arrivent par
  notification ; le dossier affiché est surveillé par un seul appel système toutes les
  700 ms.
- **Tri sans allocation** : la clé de tri de chaque nom est calculée une fois, à la
  lecture du dossier.
- **Défilement** : un cran de molette avance de 80 points (40 par défaut dans egui), à
  peu près comme GTK. Les miniatures se préparent en commençant par les vignettes
  visibles, et au plus 12 nouvelles images sont envoyées à la carte graphique par image
  affichée : pas d'à-coup en faisant défiler un dossier de photos.
- **Caches** : icônes rendues une fois par taille, textes raccourcis des vignettes,
  miniatures partagées avec Nautilus.
- **Compilation** : optimisation du programme entier (`lto`) et une seule unité de
  compilation en version finale.

Pour voir les temps de lecture et les images lentes dans le terminal :

```
FICHIERS_DEBUG=1 ./Arbora-x86_64.AppImage
```

## Limites

- Pas d'aperçu audio ou vidéo : ces fichiers s'ouvrent dans l'application par défaut.
- Aperçus LibreOffice Impress : les diapositives montrent le texte et les images
  dans l'ordre, sans la mise en page exacte (positions, fonds, formes).
- Aperçus Word et LibreOffice Writer : les zones de texte flottantes, les en-têtes et pieds de page et les
  images EMF/WMF ne sont pas affichés. Excel : les graphiques ne sont pas dessinés et les
  formules montrent la dernière valeur enregistrée dans le fichier.
- On ne peut pas glisser des fichiers depuis Arbora vers une autre application (egui ne
  sait que recevoir). Sous Wayland, un fichier déposé depuis l'extérieur va dans le
  dossier affiché, pas dans le sous-dossier survolé.
- Pas de « Rétablir » (Ctrl+Maj+Z) après une annulation.
- Étiquettes : pas encore lues ni écrites dans le format du Finder (macOS), pas de
  colonne « Étiquettes » dans la vue en liste. La vue par étiquette ne montre que les
  éléments déjà vus par Arbora.
- « Ouvrir dans une nouvelle fenêtre » lance une deuxième instance d'Arbora : les
  deux fenêtres ne partagent ni le presse-papiers interne ni l'historique d'annulation.
- Coffres Cryptomator : pas sous macOS. Sous Windows, une deuxième fenêtre d'Arbora ne
  voit pas les coffres ouverts par la première.
- Glisser des fichiers vers une autre application : Windows seulement.
- La mise à jour automatique voit les fichiers ajoutés, retirés ou renommés, mais pas
  un fichier dont seul le contenu change (taille et date sont mises à jour à la
  prochaine ouverture du dossier ou avec F5).

## Fichiers du projet

| Chemin | Rôle |
|---|---|
| `README.md`, `README.fr.md` | page d'accueil du dépôt GitHub (anglais, français) |
| `docs/GUIDE.md` | ce guide |
| `docs/images/banniere.png` | bannière du README et image d'aperçu des liens (1280 × 640) |
| `src/` | code source (voir [docs/ARCHITECTURE.md](ARCHITECTURE.md)) |
| `docs/ARCHITECTURE.md` | fonctionnement du code, fils de travail, ajout de fonctions |
| `build-appimage.sh` | compile et assemble l'AppImage |
| `bluefin-build.sh` | lance la construction dans un conteneur distrobox |
| `build-windows.sh` | compile `dist/Arbora.exe` pour Windows depuis Linux |
| `build.rs` | intègre l'icône dans le .exe Windows |
| `packaging/` | raccourci .desktop, icônes (SVG et PNG de 16 à 512 px), lanceur AppRun |
| `Cargo.toml` | dépendances et réglages de compilation |
| `LICENSE` | texte de la licence GPL-3.0 |
| `publier-github.sh` | première mise en ligne sur GitHub |
| `preparer-flathub.sh` | prépare la soumission à Flathub, ou un Flatpak de test |
| `.github/workflows/` | compilation automatique : vérification et versions |
| `packaging/arbora.metainfo.xml` | fiche des logithèques (description, captures, versions) |
| `packaging/flatpak/` | modèle du manifeste Flatpak |
| `docs/captures/` | captures d'écran (README, Flathub) |
| `src/i18n/table.rs` | traductions (anglais, allemand, italien) |

## Publier

### 1. Mettre le projet sur GitHub

Il faut un compte GitHub (gratuit) et GitHub CLI : `brew install gh` sur Bluefin, hors
conteneur. Ensuite, une seule fois, dans le dossier du projet :

```
./publier-github.sh
```

Le script ouvre la connexion à GitHub dans le navigateur, crée le dépôt public
`arbora` sur votre compte, met votre nom GitHub dans la fiche des logithèques, envoie
le code et l'étiquette de la version de `Cargo.toml`. GitHub compile alors l'AppImage
et le .exe et les place dans **Releases** (onglet **Actions** pour suivre, une dizaine
de minutes). L'adresse à donner aux gens : `https://github.com/<votre-nom>/arbora/releases`.

Si git ne connaît pas encore votre nom, le script l'indique. Une fois suffit :

```
git config --global user.name "Roberto Segalla"
git config --global user.email "votre@adresse.ch"
```

L'adresse e-mail sera visible dans l'historique public. GitHub propose une adresse
masquée (Paramètres → Emails).

### 2. Ajouter des captures d'écran

Deux images dans `docs/captures/` : `grille.png` (vue grille avec l'aperçu) et
`colonnes.png` (vue en colonnes), en 16:9 si possible, sans données personnelles.
Elles servent au README et à la fiche Flathub. Ensuite :

```
git add docs/captures
git commit -m "Captures d'écran"
git push
```

### La vitrine GitHub

La page d'accueil du dépôt est `README.md` (anglais), avec un lien vers `README.fr.md`.
Deux réglages se font sur GitHub, une fois, pour qu'elle donne envie :

- l'image d'aperçu des liens (affichée sur Mastodon, Reddit, LinkedIn, dans les
  messageries) : sur GitHub, Settings → General → Social preview → Edit → Upload an
  image, puis `docs/images/banniere.png` ;
- la description et les sujets, depuis le dossier du projet :

```
gh repo edit --description "Fast file manager written in Rust, with previews of Word, Excel, LibreOffice and PDF files" \
  --add-topic rust,file-manager,gnome,linux,windows,egui,appimage
```

### 3. Modifications et nouvelles versions

À chaque modification :

```
git add -A
git commit -m "Ce qui a changé"
git push
```

Chaque envoi est vérifié par GitHub (compilation Linux et Windows, tests).

Nouvelle version : augmenter `version` dans `Cargo.toml`, ajouter une ligne
`<release>` dans `packaging/arbora.metainfo.xml`, enregistrer, puis :

```
git tag v1.2.0
git push origin v1.2.0
```

### 4. Flathub (facultatif)

Flathub est la logithèque de Bluefin, Fedora, Ubuntu et des autres distributions :
Arbora apparaîtrait dans « Logiciels », avec les mises à jour automatiques. Après les
étapes 1 et 2 :

```
./preparer-flathub.sh test
```

Le script écrit dans `flathub/` le manifeste `io.github.<votre-nom>.Arbora.yml` (nom en minuscules, `-` devenu `_` :
`io.github.rse_1967.Arbora` pour le compte RSE-1967) et
`cargo-sources.json` (la liste des bibliothèques Rust, car Flathub compile sans
Internet), puis construit et installe le Flatpak sur votre machine pour l'essayer :
`flatpak run io.github.<votre-nom>.Arbora`. Il lance aussi le contrôle de Flathub.

Pour soumettre : sur https://github.com/flathub/flathub, faire un « fork », créer une
branche à partir de `new-pr`, y mettre les deux fichiers de `flathub/`, puis ouvrir une
« Pull Request » vers `new-pr`. Des bénévoles relisent ; comptez quelques jours à
quelques semaines, et des questions de leur part. Ils demandent en général :

- pourquoi l'accès à tous les dossiers (`--filesystem=host`) : c'est un gestionnaire de
  fichiers, la raison est admise ;
- des captures d'écran et une fiche complète (déjà prêtes) ;
- que l'auteur soit bien celui qui soumet.

Dans le Flatpak, le choix du terminal et « Définir comme gestionnaire par défaut »
fonctionnent moins bien : l'application est isolée du système. L'AppImage reste la
version la plus complète.

## Auteur et licence

`./Arbora-x86_64.AppImage --version` affiche la version
compilée : pratique pour vérifier qu'on lance bien la dernière.

Arbora a été créé par **Roberto Segalla (RSE)**. Son nom figure dans la
fenêtre « À propos » (menu principal ☰), dans `Cargo.toml` et dans les propriétés du
programme sous Windows.

Le logiciel est distribué sous licence **GNU General Public License v3.0 (GPL-3.0)**,
texte complet dans le fichier [LICENSE](../LICENSE). On peut l'utiliser, étudier son code,
le modifier et le redistribuer, à condition que toute version modifiée ou dérivée soit
aussi distribuée sous GPL-3.0, avec son code source. Il est fourni « en l'état », sans
garantie. Les bibliothèques tierces gardent leurs propres licences open source.
