<p align="center">
  <img src="docs/images/banniere.png" alt="Arbora, a fast file manager written in Rust" width="820">
</p>

<p align="center">
  <b>English</b> · <a href="README.fr.md">Français</a>
</p>

<p align="center">
  <a href="https://github.com/RSE-1967/arbora/releases/latest"><img src="https://img.shields.io/github/v/release/RSE-1967/arbora?label=version" alt="Latest version"></a>
  <a href="https://github.com/RSE-1967/arbora/actions/workflows/ci.yml"><img src="https://github.com/RSE-1967/arbora/actions/workflows/ci.yml/badge.svg" alt="Build status"></a>
  <a href="https://github.com/RSE-1967/arbora/releases"><img src="https://img.shields.io/github/downloads/RSE-1967/arbora/total?label=downloads" alt="Downloads"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-blue" alt="License GPL-3.0"></a>
  <img src="https://img.shields.io/badge/made%20with-Rust-dea584?logo=rust" alt="Made with Rust">
</p>

Arbora opens your folders instantly and shows what is inside your files before you open
them: Word, Excel and LibreOffice documents, PDF and images, even old `.doc` and `.xls`
files, without launching an office suite. It looks like GNOME Files on Linux and follows
Windows 11 conventions on Windows. Formerly known as RSE-FS.

## Download

<p align="center">
  <a href="https://github.com/RSE-1967/arbora/releases/latest/download/Arbora-x86_64.AppImage"><img src="https://img.shields.io/badge/Linux-AppImage-2a7ae2?style=for-the-badge&logo=linux&logoColor=white" alt="Download for Linux"></a>
  &nbsp;
  <a href="https://github.com/RSE-1967/arbora/releases/latest/download/Arbora.exe"><img src="https://img.shields.io/badge/Windows-.exe-0078d4?style=for-the-badge&logo=windows11&logoColor=white" alt="Download for Windows"></a>
</p>

- **Linux**: one file, any distribution. Make it executable (`chmod +x Arbora-x86_64.AppImage`)
  and run it. It adds itself to the applications menu; no AppImage integration tool needed.
- **Windows 10 and 11**: one file, nothing to install. The program is not signed yet, so
  Windows may show "Windows protected your PC": click "More info", then "Run anyway".

## Screenshots

<p align="center">
  <img src="docs/captures/grille.png" alt="Grid view with the preview pane" width="820">
</p>
<p align="center">
  <img src="docs/captures/colonnes.png" alt="Column view, like the macOS Finder" width="820">
</p>

## Features

| | |
|---|---|
| **Previews** | Images, PDF, `.docx`, `.xlsx`, `.odt`, `.ods`, `.odp`, old `.doc` and `.xls`, text and code, formatted Markdown, archives. Press Space for a quick look, like on macOS. |
| **Views** | List, grid with adjustable icon size, and Finder-style columns. |
| **Everyday work** | Tabs, search in the folder, its subfolders or everywhere (results appear while searching), sorting by several criteria at once (folders can stay sorted by name while files are sorted by date), undo, background copies, drag and drop (on Windows also out to the browser, Outlook or Teams), kDrive and OneDrive folders in the sidebar on Windows, starred files, cut and copy markers. |
| **Tags** | Ready-made status tags (To do, Done…), tags in 16 colours on files and folders (8 shared with the Finder, 8 only recognised in Arbora), a rules file for your own vocabulary, suggestions from file names, folders and document text, a view of everything with a tag, `#exams` search. Compatible with Dolphin (KDE) on Linux; kept in a local index on USB sticks and SharePoint. |
| **Create** | New text, Markdown, Word, Excel and LibreOffice documents straight from the context menu. |
| **Archives** | Extract and compress ZIP, tar.gz, tar.xz, tar.zst and 7z. |
| **Network** | SMB, SFTP, FTP, WebDAV and NFS servers, passwords kept in the system keyring. |
| **SharePoint** | Mount a Microsoft 365 SharePoint site as a regular folder, read and write (Linux, with rclone). |
| **Text editor** | Built-in editor for text, Markdown and code: UTF-8, UTF-16, ISO-8859-1 and Windows-1252 encodings, Linux or Windows line endings, find and replace. For Markdown, a formatting bar, live preview and interactive help. Optional: the system editor stays available. |
| **Cryptomator** | Double-click a Cryptomator vault to type its password and browse the decrypted files; click the padlock to lock it again. Linux and Windows; Arbora installs the official Cryptomator CLI by itself. |
| **Fits your desktop** | Follows GNOME settings live (theme, hidden files, sorting, click policy), shares the trash and bookmarks with Nautilus, can replace it as the default file manager. |
| **Languages** | English, French, German and Italian, picked from your system. |

## Build from source

You need Rust 1.80 or newer ([rustup.rs](https://rustup.rs)).

```sh
git clone https://github.com/RSE-1967/arbora.git
cd arbora
cargo build --release      # the program: target/release/arbora
./build-appimage.sh        # or a Linux AppImage
./build-windows.sh         # or a Windows .exe, built from Linux
```

The full guide (in French) covers every feature, all keyboard shortcuts and how to replace
Nautilus: [docs/GUIDE.md](docs/GUIDE.md). How the code is organised:
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

## How it was made

I teach at a vocational school in French-speaking Switzerland. I wanted a file manager
that shows the old Word and Excel files my colleagues send me without opening an office
suite, and that starts instantly. Arbora was written with the help of an AI assistant
(Claude). I designed it, tested it daily and decided every feature.

## Feedback

Bug reports and ideas are welcome in [Issues](https://github.com/RSE-1967/arbora/issues).
A screenshot and the version (`./Arbora-x86_64.AppImage --version`) help a lot.

## License

© 2026 Roberto Segalla (RSE). Arbora is free software under the
[GNU General Public License v3.0](LICENSE): you may use, study, modify and share it, as long
as modified versions stay under the GPL-3.0 with their source code. It comes with no
warranty. Third-party libraries keep their own open source licenses.
