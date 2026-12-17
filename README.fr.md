<p align="center">
  <img src="docs/images/banniere.png" alt="Arbora, un gestionnaire de fichiers rapide écrit en Rust" width="820">
</p>

<p align="center">
  <a href="README.md">English</a> · <b>Français</b>
</p>

<p align="center">
  <a href="https://github.com/RSE-1967/arbora/releases/latest"><img src="https://img.shields.io/github/v/release/RSE-1967/arbora?label=version" alt="Dernière version"></a>
  <a href="https://github.com/RSE-1967/arbora/actions/workflows/ci.yml"><img src="https://github.com/RSE-1967/arbora/actions/workflows/ci.yml/badge.svg" alt="État de la compilation"></a>
  <a href="https://github.com/RSE-1967/arbora/releases"><img src="https://img.shields.io/github/downloads/RSE-1967/arbora/total?label=t%C3%A9l%C3%A9chargements" alt="Téléchargements"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-GPL--3.0-blue" alt="Licence GPL-3.0"></a>
  <img src="https://img.shields.io/badge/%C3%A9crit%20en-Rust-dea584?logo=rust" alt="Écrit en Rust">
</p>

Arbora ouvre vos dossiers tout de suite et montre le contenu des fichiers avant de les
ouvrir : documents Word, Excel et LibreOffice, PDF et images, même les vieux `.doc` et
`.xls`, sans lancer de suite bureautique. Sous Linux, il ressemble à GNOME Fichiers ; sous
Windows, il suit les codes de Windows 11. Anciennement RSE-FS.

## Télécharger

<p align="center">
  <a href="https://github.com/RSE-1967/arbora/releases/latest/download/Arbora-x86_64.AppImage"><img src="https://img.shields.io/badge/Linux-AppImage-2a7ae2?style=for-the-badge&logo=linux&logoColor=white" alt="Télécharger pour Linux"></a>
  &nbsp;
  <a href="https://github.com/RSE-1967/arbora/releases/latest/download/Arbora.exe"><img src="https://img.shields.io/badge/Windows-.exe-0078d4?style=for-the-badge&logo=windows11&logoColor=white" alt="Télécharger pour Windows"></a>
</p>

- **Linux** : un seul fichier, pour toutes les distributions. Le rendre exécutable
  (`chmod +x Arbora-x86_64.AppImage`), puis le lancer. Il s'ajoute tout seul au menu
  des applications : pas besoin d'outil d'intégration comme Gear Lever.
- **Windows 10 et 11** : un seul fichier, rien à installer. Le programme n'est pas encore
  signé : si Windows affiche « Windows a protégé votre ordinateur », cliquer sur
  « Informations complémentaires », puis « Exécuter quand même ».

## Captures

<p align="center">
  <img src="docs/captures/grille.png" alt="Vue grille avec le panneau d'aperçu" width="820">
</p>
<p align="center">
  <img src="docs/captures/colonnes.png" alt="Vue en colonnes, comme le Finder du Mac" width="820">
</p>

## Ce qu'il sait faire

| | |
|---|---|
| **Aperçus** | Images, PDF, `.docx`, `.xlsx`, `.odt`, `.ods`, `.odp`, anciens `.doc` et `.xls`, texte et code, Markdown mis en forme, archives. Espace ouvre un aperçu rapide, comme sur Mac. |
| **Vues** | Liste, grille avec taille d'icônes réglable, colonnes comme le Finder. |
| **Au quotidien** | Onglets, recherche dans le dossier, les sous-dossiers ou partout (résultats au fil de la recherche), tri sur plusieurs critères (les dossiers peuvent rester par nom et les fichiers par date), annulation, copies en arrière-plan, glisser-déposer (sous Windows aussi vers le navigateur, Outlook ou Teams), dossiers kDrive et OneDrive dans la barre latérale sous Windows, favoris, repères sur les fichiers coupés et copiés. |
| **Étiquettes** | Étiquettes de statut prêtes à l'emploi (À traiter, Fait…), étiquettes en 16 couleurs sur les fichiers et les dossiers (8 communes avec le Finder, 8 reconnues uniquement dans Arbora), fichier de règles pour son propre vocabulaire, suggestions d'après le nom, le dossier et le texte des documents, vue de tout ce qui porte une étiquette, recherche `#examens`. Compatibles avec Dolphin (KDE) sous Linux ; index local sur les clés USB et SharePoint. |
| **Créer** | Documents texte, Markdown, Word, Excel et LibreOffice depuis le clic droit. |
| **Archives** | Extraire et compresser en ZIP, tar.gz, tar.xz, tar.zst et 7z. |
| **Réseau** | Serveurs SMB, SFTP, FTP, WebDAV et NFS, mots de passe dans le trousseau du système. |
| **SharePoint** | Un site SharePoint de Microsoft 365 s'ouvre comme un dossier ordinaire, en lecture et écriture (Linux, avec rclone). |
| **Éditeur de texte** | Éditeur intégré pour le texte, le Markdown et le code : encodages UTF-8, UTF-16, ISO-8859-1 et Windows-1252, fins de ligne Linux ou Windows, rechercher et remplacer. Pour le Markdown, barre de mise en forme, aperçu en direct et aide interactive. Au choix, ou l'éditeur du système. |
| **Cryptomator** | Un double clic sur un coffre Cryptomator demande le mot de passe et ouvre le contenu déchiffré ; un clic sur le cadenas le verrouille. Linux et Windows ; Arbora installe lui-même l'outil officiel Cryptomator CLI. |
| **Bien intégré** | Suit les réglages de GNOME en direct (thème, fichiers cachés, tri, clic), partage la corbeille et les signets avec Nautilus, peut le remplacer comme gestionnaire par défaut. |
| **Langues** | Français, anglais, allemand et italien, selon la langue du système. |

## Compiler soi-même

Il faut Rust 1.80 ou plus récent ([rustup.rs](https://rustup.rs)).

```sh
git clone https://github.com/RSE-1967/arbora.git
cd arbora
cargo build --release      # le programme : target/release/arbora
./build-appimage.sh        # ou une AppImage pour Linux
./build-windows.sh         # ou un .exe Windows, compilé depuis Linux
```

Le [guide complet](docs/GUIDE.md) décrit chaque fonction, tous les raccourcis et comment
remplacer Nautilus. L'organisation du code : [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## D'où vient Arbora

J'enseigne dans une école professionnelle en Suisse romande. Je voulais un gestionnaire de
fichiers qui démarre tout de suite et qui montre les vieux fichiers Word et Excel des
collègues sans ouvrir de suite bureautique. Arbora a été écrit avec l'aide d'une IA
(Claude). Je l'ai conçu, testé chaque jour et j'ai décidé de chaque fonction.

## Remarques et bugs

Les bugs et les idées sont bienvenus dans [Issues](https://github.com/RSE-1967/arbora/issues).
Une capture et la version (`./Arbora-x86_64.AppImage --version`) aident beaucoup.

## Licence

© 2026 Roberto Segalla (RSE). Arbora est un logiciel libre sous
[licence GNU GPL v3.0](LICENSE) : on peut l'utiliser, étudier son code, le modifier et le
redistribuer, à condition que les versions modifiées restent sous GPL-3.0 avec leur code
source. Il est fourni sans garantie. Les bibliothèques tierces gardent leurs propres
licences open source.
