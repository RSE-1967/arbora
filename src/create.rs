//! Création des principaux types de fichiers directement depuis l'application.
//! Les formats Office (docx, xlsx) et OpenDocument (odt, ods, odp) sont des archives
//! ZIP contenant du XML : on les écrit à la main, sans dépendance à LibreOffice.

use std::error::Error;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

type Res<T> = Result<T, Box<dyn Error>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NewKind {
    Folder,
    Text,
    Markdown,
    Html,
    Csv,
    Json,
    Docx,
    Odt,
    Xlsx,
    Ods,
    Odp,
}

impl NewKind {
    pub const ALL: [NewKind; 11] = [
        NewKind::Folder,
        NewKind::Text,
        NewKind::Markdown,
        NewKind::Html,
        NewKind::Csv,
        NewKind::Json,
        NewKind::Docx,
        NewKind::Odt,
        NewKind::Xlsx,
        NewKind::Ods,
        NewKind::Odp,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Folder => t!("Dossier"),
            Self::Text => t!("Document texte (.txt)"),
            Self::Markdown => t!("Notes Markdown (.md)"),
            Self::Html => t!("Page web (.html)"),
            Self::Csv => t!("Tableau CSV (.csv)"),
            Self::Json => t!("Fichier JSON (.json)"),
            Self::Docx => t!("Document Word (.docx)"),
            Self::Odt => t!("Document OpenDocument (.odt)"),
            Self::Xlsx => t!("Classeur Excel (.xlsx)"),
            Self::Ods => t!("Classeur OpenDocument (.ods)"),
            Self::Odp => t!("Présentation OpenDocument (.odp)"),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Folder => "📁",
            Self::Text => "📄",
            Self::Markdown => "📝",
            Self::Html => "🌐",
            Self::Csv => "📈",
            Self::Json => "⚙",
            Self::Docx | Self::Odt => "📝",
            Self::Xlsx | Self::Ods => "📊",
            Self::Odp => "📑",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Folder => "",
            Self::Text => "txt",
            Self::Markdown => "md",
            Self::Html => "html",
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Docx => "docx",
            Self::Odt => "odt",
            Self::Xlsx => "xlsx",
            Self::Ods => "ods",
            Self::Odp => "odp",
        }
    }

    pub fn default_name(self) -> &'static str {
        match self {
            Self::Folder => t!("Nouveau dossier"),
            Self::Text | Self::Docx | Self::Odt => t!("Nouveau document"),
            Self::Markdown => t!("Notes"),
            Self::Html => "index",
            Self::Csv | Self::Xlsx | Self::Ods => t!("Nouveau classeur"),
            Self::Json => "donnees",
            Self::Odp => t!("Nouvelle présentation"),
        }
    }

    pub fn accepts_content(self) -> bool {
        !matches!(self, Self::Folder | Self::Odp)
    }

    pub fn content_hint(self) -> &'static str {
        match self {
            Self::Csv | Self::Xlsx | Self::Ods => {
                t!("Une ligne par rangée, colonnes séparées par ;\nExemple :\nNom;Classe;Note\nDupont;MEC1;5,5")
            }
            Self::Json => "{ \"cle\": \"valeur\" }",
            Self::Html => t!("Chaque ligne devient un paragraphe"),
            _ => t!("Texte du document. Chaque ligne devient un paragraphe."),
        }
    }
}

/// Crée l'élément et renvoie son chemin.
pub fn create(dir: &Path, base_name: &str, kind: NewKind, content: &str) -> Res<PathBuf> {
    let base = base_name.trim();
    if base.is_empty() || base.contains('/') || base == "." || base == ".." {
        return Err(t!("Nom invalide").into());
    }
    let ext = kind.extension();
    let file_name = if ext.is_empty() || base.to_lowercase().ends_with(&format!(".{}", ext)) {
        base.to_string()
    } else {
        format!("{}.{}", base, ext)
    };
    let path = dir.join(&file_name);
    if path.exists() {
        return Err(tf!("« {} » existe déjà dans ce dossier", file_name).into());
    }
    let title = base.trim_end_matches(&format!(".{}", ext));

    match kind {
        NewKind::Folder => fs::create_dir(&path)?,
        NewKind::Text | NewKind::Csv => fs::write(&path, content)?,
        NewKind::Markdown => {
            let body = if content.trim().is_empty() {
                format!("# {}\n\n", title)
            } else {
                content.to_string()
            };
            fs::write(&path, body)?
        }
        NewKind::Json => {
            let body = if content.trim().is_empty() {
                "{\n}\n".to_string()
            } else {
                content.to_string()
            };
            fs::write(&path, body)?
        }
        NewKind::Html => fs::write(&path, html(title, content))?,
        NewKind::Docx => write_docx(&path, content)?,
        NewKind::Odt => write_odt(&path, content)?,
        NewKind::Xlsx => write_xlsx(&path, content)?,
        NewKind::Ods => write_ods(&path, content)?,
        NewKind::Odp => write_odp(&path)?,
    }
    Ok(path)
}

// ---------------------------------------------------------------------------
// Utilitaires
// ---------------------------------------------------------------------------

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn lines(content: &str) -> Vec<&str> {
    let v: Vec<&str> = content.lines().collect();
    if v.is_empty() {
        vec![""]
    } else {
        v
    }
}

/// Découpe le contenu en tableau : séparateur ; en priorité, sinon tabulation, sinon virgule.
fn table(content: &str) -> Vec<Vec<String>> {
    let sep = if content.contains(';') {
        ';'
    } else if content.contains('\t') {
        '\t'
    } else {
        ','
    };
    content
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.split(sep).map(|c| c.trim().to_string()).collect())
        .collect()
}

/// "5,5" ou "5.5" -> Some(5.5)
fn as_number(s: &str) -> Option<f64> {
    let t = s.trim().replace(',', ".");
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn col_letters(mut idx: usize) -> String {
    let mut s = Vec::new();
    loop {
        s.push((b'A' + (idx % 26) as u8) as char);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    s.iter().rev().collect()
}

fn write_zip(path: &Path, mimetype: Option<&str>, entries: &[(&str, String)]) -> Res<()> {
    let file = fs::File::create(path)?;
    let mut zw = ZipWriter::new(file);
    if let Some(m) = mimetype {
        // OpenDocument exige un fichier "mimetype" non compressé en première position.
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zw.start_file("mimetype", opts)?;
        zw.write_all(m.as_bytes())?;
    }
    for (name, data) in entries {
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zw.start_file(*name, opts)?;
        zw.write_all(data.as_bytes())?;
    }
    zw.finish()?;
    Ok(())
}

const XML_HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

// ---------------------------------------------------------------------------
// HTML
// ---------------------------------------------------------------------------

fn html(title: &str, content: &str) -> String {
    let mut body = String::new();
    for l in content.lines().filter(|l| !l.trim().is_empty()) {
        body.push_str(&format!("  <p>{}</p>\n", esc(l)));
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"fr-CH\">\n<head>\n  <meta charset=\"utf-8\">\n  \
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n  \
         <title>{t}</title>\n</head>\n<body>\n  <h1>{t}</h1>\n{body}</body>\n</html>\n",
        t = esc(title),
        body = body
    )
}

// ---------------------------------------------------------------------------
// Word (.docx)
// ---------------------------------------------------------------------------

fn write_docx(path: &Path, content: &str) -> Res<()> {
    let content_types = format!(
        "{XML_HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
<Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>\
</Types>"
    );
    let rels = format!(
        "{XML_HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>\
</Relationships>"
    );
    let doc_rels = format!(
        "{XML_HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>\
</Relationships>"
    );
    let styles = format!(
        "{XML_HEAD}<w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
<w:docDefaults><w:rPrDefault><w:rPr>\
<w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"Calibri\" w:cs=\"Calibri\"/>\
<w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/><w:lang w:val=\"fr-CH\"/>\
</w:rPr></w:rPrDefault>\
<w:pPrDefault><w:pPr><w:spacing w:after=\"160\" w:line=\"259\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault>\
</w:docDefaults>\
<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style>\
</w:styles>"
    );
    let mut paras = String::new();
    for l in lines(content) {
        if l.is_empty() {
            paras.push_str("<w:p/>");
        } else {
            paras.push_str(&format!(
                "<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                esc(l)
            ));
        }
    }
    // Page A4, marges 2,5 cm / 2 cm
    let document = format!(
        "{XML_HEAD}<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{paras}\
<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/>\
<w:pgMar w:top=\"1417\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1417\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/>\
</w:sectPr></w:body></w:document>"
    );
    write_zip(
        path,
        None,
        &[
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", rels),
            ("word/_rels/document.xml.rels", doc_rels),
            ("word/styles.xml", styles),
            ("word/document.xml", document),
        ],
    )
}

// ---------------------------------------------------------------------------
// Excel (.xlsx)
// ---------------------------------------------------------------------------

fn write_xlsx(path: &Path, content: &str) -> Res<()> {
    let content_types = format!(
        "{XML_HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
<Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>\
</Types>"
    );
    let rels = format!(
        "{XML_HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\
</Relationships>"
    );
    let workbook = format!(
        "{XML_HEAD}<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">\
<sheets><sheet name=\"Feuille1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"
    );
    let wb_rels = format!(
        "{XML_HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/>\
</Relationships>"
    );
    let mut rows = String::new();
    for (r, row) in table(content).iter().enumerate() {
        rows.push_str(&format!("<row r=\"{}\">", r + 1));
        for (c, cell) in row.iter().enumerate() {
            let rf = format!("{}{}", col_letters(c), r + 1);
            if cell.is_empty() {
                continue;
            }
            match as_number(cell) {
                Some(v) => rows.push_str(&format!("<c r=\"{}\"><v>{}</v></c>", rf, v)),
                None => rows.push_str(&format!(
                    "<c r=\"{}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                    rf,
                    esc(cell)
                )),
            }
        }
        rows.push_str("</row>");
    }
    let sheet = format!(
        "{XML_HEAD}<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
<sheetData>{rows}</sheetData></worksheet>"
    );
    write_zip(
        path,
        None,
        &[
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", rels),
            ("xl/workbook.xml", workbook),
            ("xl/_rels/workbook.xml.rels", wb_rels),
            ("xl/worksheets/sheet1.xml", sheet),
        ],
    )
}

// ---------------------------------------------------------------------------
// OpenDocument (.odt, .ods, .odp)
// ---------------------------------------------------------------------------

const ODF_NS: &str = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" \
xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" \
xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" \
xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" \
xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" \
xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" \
xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" \
office:version=\"1.2\"";

fn manifest(mime: &str) -> String {
    format!(
        "{XML_HEAD}<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.2\">\
<manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.2\" manifest:media-type=\"{mime}\"/>\
<manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/>\
</manifest:manifest>"
    )
}

fn write_odf(path: &Path, mime: &str, body: &str) -> Res<()> {
    let content = format!(
        "{XML_HEAD}<office:document-content {ODF_NS}><office:body>{body}</office:body></office:document-content>"
    );
    write_zip(
        path,
        Some(mime),
        &[("META-INF/manifest.xml", manifest(mime)), ("content.xml", content)],
    )
}

fn write_odt(path: &Path, content: &str) -> Res<()> {
    let mut paras = String::new();
    for l in lines(content) {
        paras.push_str(&format!("<text:p>{}</text:p>", esc(l)));
    }
    write_odf(
        path,
        "application/vnd.oasis.opendocument.text",
        &format!("<office:text>{}</office:text>", paras),
    )
}

fn write_ods(path: &Path, content: &str) -> Res<()> {
    let data = table(content);
    let mut rows = String::new();
    if data.is_empty() {
        rows.push_str("<table:table-row><table:table-cell/></table:table-row>");
    }
    for row in &data {
        rows.push_str("<table:table-row>");
        for cell in row {
            if cell.is_empty() {
                rows.push_str("<table:table-cell/>");
            } else if let Some(v) = as_number(cell) {
                rows.push_str(&format!(
                    "<table:table-cell office:value-type=\"float\" office:value=\"{v}\"><text:p>{}</text:p></table:table-cell>",
                    esc(cell)
                ));
            } else {
                rows.push_str(&format!(
                    "<table:table-cell office:value-type=\"string\"><text:p>{}</text:p></table:table-cell>",
                    esc(cell)
                ));
            }
        }
        rows.push_str("</table:table-row>");
    }
    write_odf(
        path,
        "application/vnd.oasis.opendocument.spreadsheet",
        &format!(
            "<office:spreadsheet><table:table table:name=\"Feuille1\"><table:table-column/>{}</table:table></office:spreadsheet>",
            rows
        ),
    )
}

fn write_odp(path: &Path) -> Res<()> {
    write_odf(
        path,
        "application/vnd.oasis.opendocument.presentation",
        "<office:presentation><draw:page draw:name=\"Diapositive 1\"/></office:presentation>",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lettres_colonnes() {
        assert_eq!(col_letters(0), "A");
        assert_eq!(col_letters(25), "Z");
        assert_eq!(col_letters(26), "AA");
        assert_eq!(col_letters(27), "AB");
    }

    #[test]
    fn nombres_suisses() {
        assert_eq!(as_number("5,5"), Some(5.5));
        assert_eq!(as_number("MEC1"), None);
    }
}
