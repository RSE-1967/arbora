//! Icônes de fichiers intégrées, utilisées quand le système n'a pas de thème d'icônes
//! lisible (Windows, macOS, Linux minimal). Dessins originaux dans l'esprit de
//! Windows 11 : dossier jaune, page blanche avec une pastille de couleur et
//! l'extension du fichier.
//!
//! Les SVG sont rendus une fois par taille en pixels par `Icons::raster`, comme les
//! icônes du thème : ils restent nets à toutes les échelles d'écran.

use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect};

use crate::kinds::FileKind;

pub const FOLDER_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
<defs><linearGradient id="f" x1="0" y1="0" x2="0" y2="1">
<stop offset="0" stop-color="#FFD764"/><stop offset="1" stop-color="#F6B93B"/></linearGradient></defs>
<path d="M5 15a4 4 0 0 1 4-4h14.2a4 4 0 0 1 2.9 1.2L30 16h25a4 4 0 0 1 4 4v6H5z" fill="#E3A030"/>
<rect x="5" y="21" width="54" height="34" rx="4" fill="url(#f)"/>
<rect x="5" y="21" width="54" height="1.6" rx=".8" fill="#FFE8A3"/>
</svg>"##;

pub const PAGE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">
<path d="M15 4.75h24.5L51.25 16.5v41a2.25 2.25 0 0 1-2.25 2.25H15a2.25 2.25 0 0 1-2.25-2.25V7A2.25 2.25 0 0 1 15 4.75z" fill="#FFFFFF" stroke="#C4C4C4" stroke-width="1.5"/>
<path d="M39.5 4.75V14.25a2.25 2.25 0 0 0 2.25 2.25h9.5" fill="#EDEDED" stroke="#C4C4C4" stroke-width="1.5" stroke-linejoin="round"/>
</svg>"##;

/// Couleur de la pastille selon le type de fichier
/// Icônes symboliques intégrées, pour celles qui manquent au thème du système
pub fn symbolic(name: &str) -> Option<&'static str> {
    match name {
        // Trois colonnes dans un cadre arrondi (sélecteur de vue)
        "view-columns-symbolic" => Some(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill-rule="evenodd" d="M3 2h10a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zm0 1.5a.5.5 0 0 0-.5.5v8a.5.5 0 0 0 .5.5h2.25v-9zm3.75 0v9h2.5v-9zm4 0v9H13a.5.5 0 0 0 .5-.5V4a.5.5 0 0 0-.5-.5z"/></svg>"##,
        ),
        // Cadenas fermé (verrouiller un coffre Cryptomator)
        "changes-prevent-symbolic" => Some(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill-rule="evenodd" d="M8 1a4 4 0 0 0-4 4v2H3.5A1.5 1.5 0 0 0 2 8.5v5A1.5 1.5 0 0 0 3.5 15h9a1.5 1.5 0 0 0 1.5-1.5v-5A1.5 1.5 0 0 0 12.5 7H12V5a4 4 0 0 0-4-4zm2.5 6V5a2.5 2.5 0 0 0-5 0v2z"/></svg>"##,
        ),
        // Cadenas ouvert (coffre Cryptomator déverrouillé)
        "changes-allow-symbolic" => Some(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path d="M8 1a4 4 0 0 0-4 4v2H3.5A1.5 1.5 0 0 0 2 8.5v5A1.5 1.5 0 0 0 3.5 15h9a1.5 1.5 0 0 0 1.5-1.5v-5A1.5 1.5 0 0 0 12.5 7H5.5V5a2.5 2.5 0 0 1 4.9-.7.75.75 0 0 0 1.44-.42A4 4 0 0 0 8 1z"/></svg>"##,
        ),
        _ => None,
    }
}

pub fn kind_color(kind: FileKind) -> Color32 {
    let c = |r, g, b| Color32::from_rgb(r, g, b);
    match kind {
        FileKind::Document => c(0x2f, 0x6b, 0xd6),
        FileKind::Spreadsheet => c(0x1e, 0x8c, 0x4e),
        FileKind::Presentation => c(0xd3, 0x52, 0x30),
        FileKind::Pdf => c(0xd9, 0x30, 0x25),
        FileKind::Archive => c(0xb7, 0x86, 0x1f),
        FileKind::Image => c(0x14, 0x9c, 0x94),
        FileKind::Audio => c(0xd4, 0x37, 0x7a),
        FileKind::Video => c(0x7a, 0x4d, 0xd8),
        FileKind::Code => c(0x5c, 0x6b, 0xc0),
        FileKind::Text => c(0x6e, 0x75, 0x7e),
        FileKind::Folder | FileKind::Other => c(0x8a, 0x8f, 0x96),
    }
}

/// Pastille avec l'extension (« PDF », « DOCX »), sur une icône de page déjà dessinée.
/// Sous 28 points, seule la bande de couleur est dessinée : le texte serait illisible.
pub fn paint_badge(ui: &egui::Ui, area: Rect, kind: FileKind, ext: &str, tint: Color32) {
    let s = area.width().min(area.height());
    let color = tint_color(kind_color(kind), tint);
    // Pastille qui déborde un peu à gauche de la page, comme les icônes de Windows 11
    let r = Rect::from_min_size(pos2(area.left() + s * 0.15, area.top() + s * 0.58), vec2(s * 0.50, s * 0.21));
    ui.painter().rect_filled(r, s * 0.05, color);
    if s >= 28.0 && !ext.is_empty() {
        let label: String = ext.chars().take(4).collect::<String>().to_uppercase();
        let size = (s * 0.135).min(r.height() * 0.78);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(size), tint_color(Color32::WHITE, tint));
    }
}

/// Applique la teinte d'une icône (élément coupé ou caché) à une couleur dessinée à part
fn tint_color(c: Color32, tint: Color32) -> Color32 {
    if tint == Color32::WHITE {
        return c;
    }
    let m = |a: u8, b: u8| ((a as u16 * b as u16) / 255) as u8;
    Color32::from_rgba_premultiplied(m(c.r(), tint.r()), m(c.g(), tint.g()), m(c.b(), tint.b()), m(c.a(), tint.a()))
}
