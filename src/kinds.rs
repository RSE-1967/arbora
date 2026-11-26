//! Types de fichiers (dossier, image, PDF, Word…) déduits de l'extension, avec leur
//! libellé et leur icône de secours.

use std::path::Path;

/// Catégorie d'un fichier, déduite de son extension.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileKind {
    Folder,
    Image,
    Text,
    Code,
    Document,
    Spreadsheet,
    Presentation,
    Pdf,
    Audio,
    Video,
    Archive,
    Other,
}

/// Extension en minuscules, sans le point ("" si aucune).
pub fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

impl FileKind {
    pub fn from_path(path: &Path, is_dir: bool) -> Self {
        if is_dir {
            return Self::Folder;
        }
        match extension(path).as_str() {
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "tif" | "tiff" => {
                Self::Image
            }
            "txt" | "md" | "markdown" | "log" | "rst" | "org" | "tex" | "nfo" => Self::Text,
            "rs" | "py" | "js" | "mjs" | "ts" | "jsx" | "tsx" | "c" | "h" | "cpp" | "hpp" | "cc"
            | "java" | "kt" | "go" | "rb" | "php" | "sh" | "bash" | "zsh" | "fish" | "html"
            | "htm" | "css" | "scss" | "json" | "toml" | "yaml" | "yml" | "xml" | "ini" | "cfg"
            | "conf" | "sql" | "lua" | "swift" | "cs" | "vue" | "desktop" | "service" | "lock"
            | "gitignore" | "env" => Self::Code,
            "doc" | "docx" | "odt" | "rtf" => Self::Document,
            "xls" | "xlsx" | "ods" | "csv" | "tsv" => Self::Spreadsheet,
            "ppt" | "pptx" | "odp" => Self::Presentation,
            "pdf" => Self::Pdf,
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" => Self::Audio,
            "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "m4v" => Self::Video,
            "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "zst" | "deb" | "rpm" => {
                Self::Archive
            }
            _ => Self::Other,
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Folder => "📁",
            Self::Image => "🖼",
            Self::Text => "📄",
            Self::Code => "💻",
            Self::Document => "📝",
            Self::Spreadsheet => "📊",
            Self::Presentation => "📑",
            Self::Pdf => "📕",
            Self::Audio => "🎵",
            Self::Video => "🎬",
            Self::Archive => "📦",
            Self::Other => "📃",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Folder => t!("Dossier"),
            Self::Image => t!("Image"),
            Self::Text => t!("Texte"),
            Self::Code => t!("Code source"),
            Self::Document => t!("Document"),
            Self::Spreadsheet => t!("Feuille de calcul"),
            Self::Presentation => t!("Présentation"),
            Self::Pdf => t!("Document PDF"),
            Self::Audio => t!("Audio"),
            Self::Video => t!("Vidéo"),
            Self::Archive => t!("Archive"),
            Self::Other => t!("Fichier"),
        }
    }
}
