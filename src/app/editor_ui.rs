//! Éditeur de texte intégré à Arbora : fenêtres d'édition, enregistrement dans
//! plusieurs encodages, recherche et remplacement, et pour le Markdown une barre de
//! mise en forme, un aperçu en direct et une aide interactive.
//!
//! Les encodages sont dans `crate::textenc`, la mise en forme Markdown dans
//! `crate::markdown` (testés tous deux) ; ici, seulement l'interface.
//!
//! Arbora — créé par Roberto Segalla (RSE).

use super::*;
use crate::markdown::{self, MdAction};
use crate::textenc::{self, Encoding, Eol};
use egui::text::{CCursor, CCursorRange};

/// Au-delà, l'éditeur d'egui devient lent : le fichier part dans l'application du système
pub(super) const EDIT_LIMIT: u64 = 2 * 1024 * 1024;

/// Volet de droite d'un document Markdown
#[derive(Clone, Copy, PartialEq)]
enum Side {
    /// Texte seul
    None,
    /// Texte et aperçu côte à côte
    Preview,
    /// Aperçu seul (lecture)
    Full,
    /// Texte et aide Markdown
    Help,
}

/// Question posée en haut de la fenêtre
enum Confirm {
    /// Fermer avec des changements non enregistrés
    Close,
    /// Des caractères n'existent pas dans l'encodage choisi
    Lossy { count: usize, close_after: bool },
    /// Le fichier a changé sur le disque pendant l'édition
    Changed,
}

struct FindBar {
    query: String,
    replace: String,
    case: bool,
    msg: Option<String>,
    focus: bool,
}

pub(super) struct Editor {
    id: u64,
    path: PathBuf,
    text: String,
    dirty: bool,
    /// Incrémenté à chaque changement (aperçu Markdown en cache)
    version: u64,
    enc: Encoding,
    eol: Eol,
    mtime: Option<std::time::SystemTime>,
    last_check: std::time::Instant,
    wrap: bool,
    markdown: bool,
    side: Side,
    md_cache: Option<(u64, Vec<markdown::Block>)>,
    /// Numéros de ligne affichés
    numbers: bool,
    /// (version, caractères, lignes) : comptés une fois par changement, pas à chaque image
    stats: (u64, usize, usize),
    find: Option<FindBar>,
    /// « Enregistrer sous » : nouveau nom dans le même dossier
    save_as: Option<String>,
    confirm: Option<Confirm>,
    open: bool,
    focus: bool,
    /// Fenêtre déjà placée (on ne la déplace plus en la ramenant devant)
    placed: bool,
    /// Ligne et colonne du curseur, et position (caractères) qui les a donnés
    pos: (usize, usize, usize),
}

impl Editor {
    fn text_id(&self) -> egui::Id {
        egui::Id::new(("editeur_texte", self.id))
    }

    fn changed(&mut self) {
        self.dirty = true;
        self.version += 1;
    }

    fn name(&self) -> String {
        name_of(&self.path)
    }
}

/// Peut-on ouvrir ce fichier dans l'éditeur ?
pub(super) fn editable(p: &Path) -> bool {
    use crate::kinds::FileKind;
    let kind = FileKind::from_path(p, false);
    if matches!(kind, FileKind::Text | FileKind::Code) {
        return true;
    }
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "csv" | "tsv" | "srt" | "vtt" | "bat" | "cmd" | "ps1" | "reg" | "properties" | "mdx")
        || (ext.is_empty() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
}

/// Sélection actuelle (en caractères) de la zone de texte
fn selection(ctx: &egui::Context, id: egui::Id) -> Option<(usize, usize)> {
    let st = egui::TextEdit::load_state(ctx, id)?;
    let r = st.cursor.char_range()?;
    let [a, b] = r.sorted();
    Some((a.index, b.index))
}

/// Sélectionne (a, b) dans la zone de texte et lui rend la main
fn select(ctx: &egui::Context, id: egui::Id, a: usize, b: usize) {
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    st.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(a), CCursor::new(b))));
    egui::TextEdit::store_state(ctx, id, st);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// Position en caractères de la n-ième occurrence trouvée après `from`
fn find_from(text: &str, query: &str, from: usize, case: bool, backwards: bool) -> Option<(usize, usize)> {
    if query.is_empty() {
        return None;
    }
    let (hay, needle) = if case { (text.to_string(), query.to_string()) } else { (text.to_lowercase(), query.to_lowercase()) };
    // Les minuscules peuvent changer la longueur (rare) : on retombe sur la casse exacte
    let (hay, needle) = if hay.chars().count() == text.chars().count() { (hay, needle) } else { (text.to_string(), query.to_string()) };
    let chars: Vec<char> = hay.chars().collect();
    let n: Vec<char> = needle.chars().collect();
    if n.len() > chars.len() {
        return None;
    }
    let hit = |i: usize| chars[i..i + n.len()] == n[..];
    let last = chars.len() - n.len();
    let found = if backwards {
        (0..from.min(last + 1)).rev().find(|&i| hit(i)).or_else(|| (0..=last).rev().find(|&i| hit(i)))
    } else {
        (from.min(last + 1)..=last).find(|&i| hit(i)).or_else(|| (0..=last).find(|&i| hit(i)))
    };
    found.map(|i| (i, i + n.len()))
}

/// Remplace toutes les occurrences ; rend leur nombre
fn replace_all(text: &mut String, query: &str, by: &str, case: bool) -> usize {
    if query.is_empty() {
        return 0;
    }
    let mut out = String::with_capacity(text.len());
    let mut count = 0;
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let at = if case {
            rest.find(query)
        } else {
            // Recherche sans casse, caractère par caractère
            rest.char_indices().map(|(i, _)| i).find(|&i| {
                let tail = &rest[i..];
                let mut a = tail.chars().flat_map(char::to_lowercase);
                query.chars().flat_map(char::to_lowercase).all(|q| a.next() == Some(q))
            })
        };
        let Some(at) = at else { break };
        // Longueur de l'occurrence dans le texte (sans casse : même nombre de caractères)
        let len = rest[at..].char_indices().nth(query.chars().count()).map_or(rest.len() - at, |(i, _)| i);
        out.push_str(&rest[..at]);
        out.push_str(by);
        rest = &rest[at + len..];
        count += 1;
    }
    out.push_str(rest);
    if count > 0 {
        *text = out;
    }
    count
}

impl FileManager {
    /// Ouvre un fichier dans l'éditeur d'Arbora (ou ramène sa fenêtre devant)
    pub(super) fn open_editor(&mut self, p: &Path) {
        if let Some(ed) = self.editors.iter_mut().find(|e| e.path == p) {
            ed.focus = true;
            return;
        }
        let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        if size > EDIT_LIMIT {
            self.error(tf!("« {} » est trop grand pour l'éditeur d'Arbora (plus de 2 Mo).", name_of(p)));
            return;
        }
        let bytes = match std::fs::read(p) {
            Ok(b) => b,
            Err(e) => {
                self.error(tf!("Impossible d'ouvrir « {} » : {}", name_of(p), e));
                return;
            }
        };
        if textenc::looks_binary(&bytes) {
            self.error(tf!("« {} » n'est pas un fichier texte.", name_of(p)));
            return;
        }
        let d = textenc::decode(&bytes);
        let markdown = matches!(
            p.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref(),
            Some("md" | "markdown" | "mdown" | "mkd" | "mdx")
        );
        self.next_editor += 1;
        self.editors.push(Editor {
            id: self.next_editor,
            path: p.to_path_buf(),
            text: d.text,
            dirty: false,
            version: 0,
            enc: d.encoding,
            eol: d.eol,
            mtime: std::fs::metadata(p).and_then(|m| m.modified()).ok(),
            last_check: std::time::Instant::now(),
            wrap: true,
            markdown,
            side: if markdown { Side::Preview } else { Side::None },
            md_cache: None,
            numbers: true,
            stats: (u64::MAX, 0, 1),
            find: None,
            save_as: None,
            confirm: None,
            open: true,
            focus: true,
            placed: false,
            pos: (1, 1, usize::MAX),
        });
    }

    /// Des documents ont-ils des changements non enregistrés ?
    pub(super) fn editors_dirty(&self) -> bool {
        self.editors.iter().any(|e| e.dirty)
    }

    /// Enregistre ; rend vrai si c'est fait. Avec des caractères que l'encodage ne
    /// connaît pas, demande d'abord (sauf `force`).
    fn editor_save(&mut self, ed: &mut Editor, force: bool, close_after: bool) -> bool {
        let (bytes, lost) = textenc::encode(&ed.text, ed.enc, ed.eol);
        if lost > 0 && !force {
            ed.confirm = Some(Confirm::Lossy { count: lost, close_after });
            return false;
        }
        // Écriture sur place (pas de fichier temporaire renommé) : le fichier garde
        // ses étiquettes, ses droits et son lien dans kDrive
        match std::fs::write(&ed.path, bytes) {
            Ok(()) => {
                ed.dirty = false;
                ed.mtime = std::fs::metadata(&ed.path).and_then(|m| m.modified()).ok();
                self.info(tf!("« {} » enregistré ({})", ed.name(), ed.enc.label()));
                if close_after {
                    ed.open = false;
                }
                true
            }
            Err(e) => {
                self.error(tf!("Impossible d'enregistrer « {} » : {}", ed.name(), e));
                false
            }
        }
    }

    /// Toutes les fenêtres d'édition
    pub(super) fn editors_ui(&mut self, ctx: &egui::Context) {
        self.editor_focus = false;
        if self.editors.is_empty() {
            return;
        }
        let mut eds = std::mem::take(&mut self.editors);
        for ed in eds.iter_mut() {
            self.editor_window(ctx, ed);
        }
        eds.retain(|e| e.open);
        // Fenêtres ouvertes pendant ce passage (« Enregistrer sous »)
        eds.append(&mut self.editors);
        self.editors = eds;
    }

    fn editor_window(&mut self, ctx: &egui::Context, ed: &mut Editor) {
        let text_id = ed.text_id();
        let has_focus = ctx.memory(|m| m.has_focus(text_id));
        let find_focus = ctx.memory(|m| m.focused()).is_some_and(|f| f == egui::Id::new(("editeur_chercher", ed.id)) || f == egui::Id::new(("editeur_remplacer", ed.id)));
        if has_focus || find_focus || ed.save_as.is_some() {
            self.editor_focus = true;
        }

        // Le fichier a-t-il changé sur le disque ? (toutes les 2 s)
        if ed.last_check.elapsed() > Duration::from_secs(2) {
            ed.last_check = std::time::Instant::now();
            let now = std::fs::metadata(&ed.path).and_then(|m| m.modified()).ok();
            if now.is_some() && now != ed.mtime && ed.confirm.is_none() {
                if ed.dirty {
                    ed.confirm = Some(Confirm::Changed);
                } else {
                    self.editor_reload(ed);
                }
            }
        }
        ctx.request_repaint_after(Duration::from_secs(2));

        // Raccourcis de cette fenêtre (avant la zone de texte, qui les mangerait)
        let mut md_action: Option<MdAction> = None;
        let mut save = false;
        if has_focus || find_focus {
            let shortcut = |m: egui::Modifiers, k: Key| ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(m, k)));
            if shortcut(egui::Modifiers::COMMAND, Key::S) {
                save = true;
            }
            if shortcut(egui::Modifiers::COMMAND, Key::F) {
                let f = ed.find.get_or_insert(FindBar { query: String::new(), replace: String::new(), case: false, msg: None, focus: true });
                f.focus = true;
                // Texte sélectionné : il devient la recherche
                if let Some((a, b)) = selection(ctx, text_id).filter(|(a, b)| a != b && b - a < 200) {
                    f.query = ed.text.chars().skip(a).take(b - a).collect();
                }
            }
            if ed.markdown && has_focus {
                if shortcut(egui::Modifiers::COMMAND, Key::B) {
                    md_action = Some(MdAction::Bold);
                } else if shortcut(egui::Modifiers::COMMAND, Key::I) {
                    md_action = Some(MdAction::Italic);
                } else if shortcut(egui::Modifiers::COMMAND, Key::K) {
                    md_action = Some(MdAction::Link);
                }
            }
            if find_focus && ctx.input(|i| i.key_pressed(Key::Escape)) {
                ed.find = None;
                ctx.memory_mut(|m| m.request_focus(text_id));
            }
        }

        let title = format!("{}{} — {}", if ed.dirty { "• " } else { "" }, ed.name(), t!("Éditeur d'Arbora"));
        let mut win_open = true;
        let mut win = egui::Window::new(title)
            .id(egui::Id::new(("editeur", ed.id)))
            .default_size([900.0, 600.0])
            .min_width(480.0)
            .min_height(280.0)
            .resizable(true)
            .collapsible(true)
            .open(&mut win_open);
        if ed.focus {
            ed.focus = false;
            ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, egui::Id::new(("editeur", ed.id))));
            ctx.memory_mut(|m| m.request_focus(text_id));
            if !ed.placed {
                ed.placed = true;
                // Les fenêtres suivantes se décalent un peu, pour rester visibles
                win = win.current_pos(ctx.screen_rect().center() - vec2(450.0, 300.0) + vec2(24.0, 24.0) * ((ed.id % 6) as f32));
            }
        }
        let mut do_close = false;
        let mut save_as_go: Option<String> = None;
        let mut reload = false;
        // Enregistrer depuis une question : (fermer ensuite, malgré les caractères perdus)
        let mut force_save: Option<(bool, bool)> = None;
        let mut clear_confirm = false;
        let mut keep_mine = false;

        let shown = win.show(ctx, |ui| {
            // ---- Questions en attente
            if let Some(c) = &ed.confirm {
                let warn = ui.visuals().warn_fg_color;
                egui::Frame::none().fill(ui.visuals().faint_bg_color).inner_margin(8.0).rounding(6.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    match c {
                        Confirm::Close => {
                            ui.label(RichText::new(t!("Ce document a des changements non enregistrés.")).color(warn));
                            ui.horizontal(|ui| {
                                if ui.button(t!("Enregistrer")).clicked() {
                                    force_save = Some((true, false));
                                }
                                if ui.button(t!("Fermer sans enregistrer")).clicked() {
                                    do_close = true;
                                }
                                if ui.button(t!("Annuler")).clicked() {
                                    clear_confirm = true;
                                }
                            });
                        }
                        Confirm::Lossy { count, close_after } => {
                            ui.label(RichText::new(tf!("{} caractères n'existent pas en {} : ils seront remplacés par « ? ».", count, ed.enc.label())).color(warn));
                            let close_after = *close_after;
                            ui.horizontal(|ui| {
                                if ui.button(t!("Enregistrer quand même")).clicked() {
                                    force_save = Some((close_after, true));
                                }
                                if ui.button(t!("Enregistrer en UTF-8")).clicked() {
                                    force_save = Some((close_after, false));
                                    clear_confirm = true;
                                    keep_mine = true;
                                }
                                if ui.button(t!("Annuler")).clicked() {
                                    clear_confirm = true;
                                }
                            });
                        }
                        Confirm::Changed => {
                            ui.label(RichText::new(t!("Le fichier a été modifié par un autre programme.")).color(warn));
                            ui.horizontal(|ui| {
                                if ui.button(t!("Recharger (perdre mes changements)")).clicked() {
                                    reload = true;
                                }
                                if ui.button(t!("Garder ma version")).clicked() {
                                    keep_mine = true;
                                    clear_confirm = true;
                                }
                            });
                        }
                    }
                });
                ui.add_space(4.0);
            }

            // ---- Barre d'outils : fichier, format du fichier, affichage, mise en forme
            let faint = ui.visuals().faint_bg_color;
            egui::Frame::none().fill(faint).rounding(8.0).inner_margin(egui::Margin::symmetric(8.0, 6.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    ui.spacing_mut().item_spacing.x = 6.0;
                    // Enregistrer : mis en avant tant qu'il y a des changements
                    let accent = ui.visuals().selection.bg_fill;
                    let mut save_btn = egui::Button::new(RichText::new(t!("Enregistrer")).strong());
                    if ed.dirty {
                        save_btn = save_btn.fill(accent);
                    }
                    if ui.add_enabled(ed.dirty, save_btn).on_hover_text(t!("Ctrl+S")).clicked() {
                        save = true;
                    }
                    if ui.button(t!("Enregistrer sous…")).clicked() {
                        ed.save_as = Some(ed.name());
                    }
                    ui.separator();
                    // Encodage et fins de ligne utilisés au prochain enregistrement
                    let before = (ed.enc, ed.eol);
                    egui::ComboBox::from_id_salt(("enc", ed.id))
                        .selected_text(ed.enc.label())
                        .width(110.0)
                        .show_ui(ui, |ui| {
                            for e in Encoding::ALL {
                                ui.selectable_value(&mut ed.enc, e, e.label());
                            }
                        })
                        .response
                        .on_hover_text(t!("Encodage à l'enregistrement"));
                    egui::ComboBox::from_id_salt(("eol", ed.id))
                        .selected_text(ed.eol.label())
                        .width(64.0)
                        .show_ui(ui, |ui| {
                            for e in Eol::ALL {
                                let tip = match e {
                                    Eol::Lf => t!("Linux, Mac"),
                                    Eol::CrLf => t!("Windows"),
                                    Eol::Cr => t!("ancien Mac"),
                                };
                                ui.selectable_value(&mut ed.eol, e, e.label()).on_hover_text(tip);
                            }
                        })
                        .response
                        .on_hover_text(t!("Fins de ligne"));
                    if (ed.enc, ed.eol) != before {
                        ed.dirty = true;
                    }
                    ui.separator();
                    ui.toggle_value(&mut ed.wrap, t!("Retour à la ligne"));
                    ui.toggle_value(&mut ed.numbers, t!("Numéros de ligne"));
                    if ui.button(t!("Rechercher")).on_hover_text(t!("Ctrl+F")).clicked() {
                        ed.find = Some(FindBar { query: String::new(), replace: String::new(), case: false, msg: None, focus: true });
                    }
                });
                // Markdown : affichage (boutons groupés) puis mise en forme en un clic.
                // Les boutons groupés sont dans une rangée non repliable : dans une
                // rangée repliable, leur cadre recevait une largeur trop étroite et
                // les libellés se coupaient lettre par lettre.
                if ed.markdown {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        egui::Frame::none().fill(ui.visuals().extreme_bg_color).rounding(6.0).inner_margin(2.0).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 2.0;
                                for (mode, label) in [
                                    (Side::None, t!("Texte")),
                                    (Side::Preview, t!("Côte à côte")),
                                    (Side::Full, t!("Aperçu")),
                                    (Side::Help, t!("Aide Markdown")),
                                ] {
                                    if ui.selectable_label(ed.side == mode, label).clicked() {
                                        ed.side = mode;
                                    }
                                }
                            });
                        });
                    });
                }
                if ed.markdown && ed.side != Side::Full {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let acts = [
                            (RichText::new(t!("Titre")).strong(), MdAction::H1),
                            (RichText::new(t!("Sous-titre")), MdAction::H2),
                            (RichText::new(t!("Gras")).strong(), MdAction::Bold),
                            (RichText::new(t!("Italique")).italics(), MdAction::Italic),
                            (RichText::new(t!("Lien")).underline(), MdAction::Link),
                            (RichText::new(t!("Liste")), MdAction::Bullet),
                            (RichText::new(t!("Numéros")), MdAction::Numbered),
                            (RichText::new(t!("Case")), MdAction::Task),
                            (RichText::new(t!("Citation")), MdAction::Quote),
                            (RichText::new(t!("Code")).monospace(), MdAction::Code),
                            (RichText::new(t!("Tableau")), MdAction::Table),
                        ];
                        for (label, act) in acts {
                            let (_, syntax, _) = act.help();
                            if ui.add(egui::Button::new(label.size(12.5)).frame(true)).on_hover_text(syntax).clicked() {
                                md_action = Some(act);
                            }
                        }
                    });
                }
            });
            ui.add_space(4.0);

            // ---- Enregistrer sous : nouveau nom dans le même dossier
            if let Some(name) = ed.save_as.as_mut() {
                ui.horizontal(|ui| {
                    ui.label(t!("Nouveau nom"));
                    let r = ui.add(egui::TextEdit::singleline(name).desired_width(240.0));
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        save_as_go = Some(name.clone());
                    }
                    if ui.button(t!("Enregistrer")).clicked() {
                        save_as_go = Some(name.clone());
                    }
                    if ui.button(t!("Annuler")).clicked() {
                        save_as_go = Some(String::new());
                    }
                });
            }

            // ---- Recherche et remplacement
            let mut find_cmd: Option<i8> = None; // 1 suivant, -1 précédent, 2 remplacer, 3 tout
            if let Some(f) = ed.find.as_mut() {
                ui.horizontal_wrapped(|ui| {
                    let r = ui.add(egui::TextEdit::singleline(&mut f.query).id(egui::Id::new(("editeur_chercher", ed.id))).hint_text(t!("Rechercher")).desired_width(180.0));
                    if f.focus {
                        r.request_focus();
                        f.focus = false;
                    }
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        find_cmd = Some(if ui.input(|i| i.modifiers.shift) { -1 } else { 1 });
                        r.request_focus();
                    }
                    if ui.button("◀").on_hover_text(t!("Précédent")).clicked() {
                        find_cmd = Some(-1);
                    }
                    if ui.button("▶").on_hover_text(t!("Suivant")).clicked() {
                        find_cmd = Some(1);
                    }
                    ui.add(egui::TextEdit::singleline(&mut f.replace).id(egui::Id::new(("editeur_remplacer", ed.id))).hint_text(t!("Remplacer par")).desired_width(150.0));
                    if ui.button(t!("Remplacer")).clicked() {
                        find_cmd = Some(2);
                    }
                    if ui.button(t!("Tout remplacer")).clicked() {
                        find_cmd = Some(3);
                    }
                    ui.checkbox(&mut f.case, t!("Majuscules"));
                    if let Some(m) = &f.msg {
                        ui.label(RichText::new(m.as_str()).weak());
                    }
                    if ui.button(t!("Fermer")).clicked() {
                        find_cmd = Some(0);
                    }
                });
            }
            if let Some(cmd) = find_cmd {
                let sel = selection(ctx, text_id).unwrap_or((0, 0));
                if cmd == 0 {
                    ed.find = None;
                    ctx.memory_mut(|m| m.request_focus(text_id));
                } else if let Some(f) = ed.find.as_mut() {
                    let (q, by, case) = (f.query.clone(), f.replace.clone(), f.case);
                    match cmd {
                        3 => {
                            let n = replace_all(&mut ed.text, &q, &by, case);
                            f.msg = Some(tf!("{} remplacements", n));
                            // Champs un à un : `f` tient déjà `ed.find`
                            if n > 0 {
                                ed.dirty = true;
                                ed.version += 1;
                            }
                        }
                        _ => {
                            let mut from = if cmd == -1 { sel.0 } else { sel.1 };
                            // Remplacer : la sélection actuelle si c'est bien le texte cherché
                            if cmd == 2 && sel.0 != sel.1 {
                                let cur: String = ed.text.chars().skip(sel.0).take(sel.1 - sel.0).collect();
                                let same = if case { cur == q } else { cur.to_lowercase() == q.to_lowercase() };
                                if same {
                                    let start = ed.text.char_indices().nth(sel.0).map_or(ed.text.len(), |(i, _)| i);
                                    let end = ed.text.char_indices().nth(sel.1).map_or(ed.text.len(), |(i, _)| i);
                                    ed.text.replace_range(start..end, &by);
                                    ed.dirty = true;
                                    ed.version += 1;
                                    from = sel.0 + by.chars().count();
                                }
                            }
                            match find_from(&ed.text, &q, from, case, cmd == -1) {
                                Some((a, b)) => {
                                    f.msg = None;
                                    select(ctx, text_id, a, b);
                                }
                                None => f.msg = Some(t!("Introuvable").to_string()),
                            }
                        }
                    }
                }
            }

            // ---- Mise en forme demandée (bouton, raccourci ou aide)
            let apply = |ed: &mut Editor, act: MdAction| {
                let sel = selection(ctx, text_id).unwrap_or_else(|| {
                    let n = ed.text.chars().count();
                    (n, n)
                });
                let (a, b) = markdown::apply(&mut ed.text, sel, act);
                ed.changed();
                select(ctx, text_id, a, b);
            };
            if let Some(act) = md_action.take() {
                apply(ed, act);
            }

            // ---- Statistiques (caractères, lignes) recalculées seulement après un changement
            if ed.stats.0 != ed.version {
                let (mut chars, mut lines) = (0usize, 1usize);
                for c in ed.text.chars() {
                    chars += 1;
                    if c == '\n' {
                        lines += 1;
                    }
                }
                ed.stats = (ed.version, chars, lines);
            }

            let side = if ed.markdown { ed.side } else { Side::None };
            let mut help_click: Option<MdAction> = None;
            let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
            // Texte : fond des champs de saisie ; aperçu et aide : fond « papier » de la fenêtre
            let text_bg = ui.visuals().extreme_bg_color;
            let paper_bg = ui.visuals().window_fill;
            let weak = ui.visuals().weak_text_color();
            let pane_title = |ui: &mut egui::Ui, title: &str| {
                ui.label(RichText::new(title.to_uppercase()).small().strong().color(weak));
                ui.add_space(2.0);
            };

            // Zone de texte avec numéros de ligne
            let show_text = |ui: &mut egui::Ui, ed: &mut Editor| {
                let font = egui::TextStyle::Monospace.resolve(ui.style());
                let digits = (ed.stats.2.max(1).ilog10() + 1).max(2) as f32;
                let gutter = if ed.numbers { ui.fonts(|f| f.glyph_width(&font, '0')) * digits + 16.0 } else { 4.0 };
                egui::ScrollArea::both().id_salt(("editeur_defil", ed.id)).auto_shrink([false, false]).show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(gutter);
                        let wrap = ed.wrap;
                        let mut layouter = |ui: &egui::Ui, s: &str, w: f32| {
                            let font = egui::TextStyle::Monospace.resolve(ui.style());
                            let job = egui::text::LayoutJob::simple(s.to_owned(), font, ui.visuals().text_color(), if wrap { w } else { f32::INFINITY });
                            ui.fonts(|f| f.layout_job(job))
                        };
                        let out = egui::TextEdit::multiline(&mut ed.text)
                            .id(text_id)
                            .code_editor()
                            .lock_focus(true)
                            .frame(false)
                            .desired_width(if ed.wrap { ui.available_width() } else { f32::INFINITY })
                            .desired_rows(20)
                            .layouter(&mut layouter)
                            .show(ui);
                        // Numéros des lignes visibles seulement (les autres ne coûtent rien)
                        if ed.numbers {
                            let painter = ui.painter();
                            let clip = ui.clip_rect();
                            let x = out.galley_pos.x - 8.0;
                            let (mut line, mut start) = (1usize, true);
                            for row in &out.galley.rows {
                                let y = out.galley_pos.y + row.rect.min.y;
                                if y > clip.bottom() {
                                    break;
                                }
                                if start && y + row.rect.height() >= clip.top() {
                                    let c = if line == ed.pos.0 { ui.visuals().text_color() } else { weak };
                                    painter.text(pos2(x, y), Align2::RIGHT_TOP, line.to_string(), font.clone(), c);
                                }
                                if row.ends_with_newline {
                                    line += 1;
                                    start = true;
                                } else {
                                    start = false;
                                }
                            }
                        }
                        if out.response.changed() {
                            ed.changed();
                        }
                        // Ligne et colonne, recalculées seulement si le curseur a bougé
                        if let Some(r) = out.cursor_range {
                            let i = r.primary.ccursor.index;
                            if i != ed.pos.2 {
                                let (mut line, mut col) = (1, 1);
                                for c in ed.text.chars().take(i) {
                                    if c == '\n' {
                                        line += 1;
                                        col = 1;
                                    } else {
                                        col += 1;
                                    }
                                }
                                ed.pos = (line, col, i);
                            }
                        }
                    });
                });
            };

            // Aperçu en direct, analysé seulement après un changement
            let show_preview = |ui: &mut egui::Ui, ed: &mut Editor| {
                if ed.md_cache.as_ref().map(|c| c.0) != Some(ed.version) {
                    ed.md_cache = Some((ed.version, markdown::parse(&ed.text)));
                }
                egui::ScrollArea::vertical().id_salt(("editeur_apercu", ed.id)).auto_shrink([false, false]).show(ui, |ui| {
                    if let Some((_, blocks)) = &ed.md_cache {
                        markdown::show(ui, blocks);
                    }
                });
            };

            // ---- Barre d'état, en bas
            egui::TopBottomPanel::bottom(egui::Id::new(("editeur_etat", ed.id)))
                .frame(egui::Frame::none().inner_margin(egui::Margin { left: 2.0, right: 2.0, top: 6.0, bottom: 0.0 }))
                .show_inside(ui, |ui| {
                    ui.horizontal(|ui| {
                        let pill = |ui: &mut egui::Ui, text: String| {
                            egui::Frame::none().fill(faint).rounding(10.0).inner_margin(egui::Margin::symmetric(8.0, 2.0)).show(ui, |ui| {
                                ui.label(RichText::new(text).small());
                            });
                        };
                        pill(ui, tf!("Ligne {}, colonne {}", ed.pos.0, ed.pos.1));
                        pill(ui, format!("{} · {}", ed.enc.label(), ed.eol.label()));
                        pill(ui, tf!("{} caractères", ed.stats.1));
                        pill(ui, tf!("{} lignes", ed.stats.2));
                        if ed.markdown {
                            pill(ui, "Markdown".to_string());
                        }
                        if ed.dirty {
                            ui.label(RichText::new(t!("Modifié")).small().color(ui.visuals().warn_fg_color));
                        }
                    });
                });

            // ---- Volet de droite : aperçu ou aide, séparé par une poignée qu'on peut tirer
            if matches!(side, Side::Preview | Side::Help) {
                egui::SidePanel::right(egui::Id::new(("editeur_cote", ed.id)))
                    .resizable(true)
                    .default_width((ui.available_width() * 0.5).max(200.0))
                    .min_width(180.0)
                    .frame(
                        egui::Frame::none()
                            .fill(paper_bg)
                            .stroke(stroke)
                            .rounding(6.0)
                            .inner_margin(10.0)
                            .outer_margin(egui::Margin { left: 8.0, right: 0.0, top: 0.0, bottom: 0.0 }),
                    )
                    .show_inside(ui, |ui| {
                        if side == Side::Preview {
                            pane_title(ui, t!("Aperçu"));
                            show_preview(ui, ed);
                        } else {
                            pane_title(ui, t!("Aide Markdown"));
                            ui.label(RichText::new(t!("Cliquez sur une ligne pour l'appliquer au texte sélectionné.")).small().weak());
                            ui.add_space(6.0);
                            egui::ScrollArea::vertical().id_salt(("editeur_aide", ed.id)).auto_shrink([false, false]).show(ui, |ui| {
                                egui::Grid::new(("aide_md", ed.id)).striped(true).spacing([10.0, 6.0]).show(ui, |ui| {
                                    for act in MdAction::ALL {
                                        let (name, syntax, note) = act.help();
                                        if ui.button(name).clicked() {
                                            help_click = Some(act);
                                        }
                                        ui.vertical(|ui| {
                                            ui.label(RichText::new(syntax).monospace());
                                            if !note.is_empty() {
                                                ui.label(RichText::new(note).small().weak());
                                            }
                                        });
                                        ui.end_row();
                                    }
                                });
                            });
                        }
                    });
            }

            // ---- Texte (ou aperçu seul), au centre
            let center_bg = if side == Side::Full { paper_bg } else { text_bg };
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(center_bg).stroke(stroke).rounding(6.0).inner_margin(egui::Margin::symmetric(6.0, 8.0)))
                .show_inside(ui, |ui| {
                    if side == Side::Full {
                        pane_title(ui, t!("Aperçu"));
                        show_preview(ui, ed);
                    } else {
                        if side != Side::None {
                            pane_title(ui, "Markdown");
                        }
                        show_text(ui, ed);
                    }
                });
            if let Some(act) = help_click {
                apply(ed, act);
            }
        });
        // Pointeur sur la fenêtre : les touches sont pour l'éditeur (pas de Suppr qui
        // partirait sur les fichiers après un clic sur un bouton de l'éditeur)
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        if let (Some(s), Some(p)) = (shown, pointer) {
            if s.response.rect.contains(p) {
                self.editor_focus = true;
            }
        }

        // ---- Après la fenêtre : enregistrer, fermer, recharger
        if keep_mine {
            match ed.confirm {
                // « Enregistrer en UTF-8 » : tous les caractères y existent
                Some(Confirm::Lossy { .. }) => ed.enc = Encoding::Utf8,
                // « Garder ma version » : le fichier du disque sera remplacé au prochain enregistrement
                _ => ed.mtime = std::fs::metadata(&ed.path).and_then(|m| m.modified()).ok(),
            }
        }
        if clear_confirm {
            ed.confirm = None;
        }
        if reload {
            self.editor_reload(ed);
        }
        if let Some((close_after, force)) = force_save {
            ed.confirm = None;
            self.editor_save(ed, force, close_after);
        } else if save {
            self.editor_save(ed, false, false);
        }
        if let Some(name) = save_as_go {
            ed.save_as = None;
            let name = name.trim().to_string();
            if !name.is_empty() && name != ed.name() {
                let dest = ed.path.with_file_name(&name);
                if dest.exists() {
                    self.error(tf!("« {} » existe déjà.", name));
                    ed.save_as = Some(name);
                } else {
                    let (bytes, _) = textenc::encode(&ed.text, ed.enc, ed.eol);
                    match std::fs::write(&dest, bytes) {
                        Ok(()) => {
                            ed.path = dest;
                            ed.dirty = false;
                            ed.mtime = std::fs::metadata(&ed.path).and_then(|m| m.modified()).ok();
                            self.info(tf!("« {} » enregistré ({})", ed.name(), ed.enc.label()));
                            self.reload();
                        }
                        Err(e) => self.error(tf!("Impossible d'enregistrer « {} » : {}", name, e)),
                    }
                }
            }
        }
        if !win_open {
            if ed.dirty {
                ed.confirm = Some(Confirm::Close);
            } else {
                ed.open = false;
            }
        }
        if do_close {
            ed.open = false;
        }
    }

    fn editor_reload(&mut self, ed: &mut Editor) {
        match std::fs::read(&ed.path) {
            Ok(bytes) => {
                let d = textenc::decode(&bytes);
                ed.text = d.text;
                ed.enc = d.encoding;
                ed.eol = d.eol;
                ed.dirty = false;
                ed.version += 1;
                ed.confirm = None;
                ed.mtime = std::fs::metadata(&ed.path).and_then(|m| m.modified()).ok();
            }
            Err(e) => self.error(tf!("Impossible d'ouvrir « {} » : {}", ed.name(), e)),
        }
    }

    /// Fermeture d'Arbora avec des documents non enregistrés : la question
    pub(super) fn quit_ui(&mut self, ctx: &egui::Context) {
        if !self.quit_confirm {
            return;
        }
        let names: Vec<String> = self.editors.iter().filter(|e| e.dirty).map(|e| e.name()).collect();
        let body = names.join(", ");
        match dialog::alert(
            ctx,
            &self.palette,
            &dialog::Alert {
                id: "quitter_editeur",
                heading: t!("Des documents ne sont pas enregistrés"),
                body: &body,
                buttons: &[
                    (t!("Annuler"), dialog::Look::Normal),
                    (t!("Quitter sans enregistrer"), dialog::Look::Destructive),
                    (t!("Tout enregistrer et quitter"), dialog::Look::Suggested),
                ],
                cancel: 0,
                default: Some(2),
            },
            |_| {},
        ) {
            Some(0) => self.quit_confirm = false,
            Some(1) => {
                self.quit_confirm = false;
                self.quit_anyway = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(_) => {
                self.quit_confirm = false;
                let mut eds = std::mem::take(&mut self.editors);
                let mut all = true;
                for ed in eds.iter_mut().filter(|e| e.dirty) {
                    all &= self.editor_save(ed, false, false);
                }
                eds.append(&mut self.editors);
                self.editors = eds;
                // Un document demande une confirmation (encodage) : on reste ouvert
                if all {
                    self.quit_anyway = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recherche() {
        let t = "Le chat. Un Chat. le CHAT";
        assert_eq!(find_from(t, "chat", 0, false, false), Some((3, 7)));
        assert_eq!(find_from(t, "chat", 7, false, false), Some((12, 16)));
        assert_eq!(find_from(t, "chat", 16, false, false), Some((21, 25)));
        // Après la dernière : on repart du début
        assert_eq!(find_from(t, "chat", 25, false, false), Some((3, 7)));
        assert_eq!(find_from(t, "chat", 0, true, false), Some((3, 7)));
        assert_eq!(find_from(t, "Chat", 0, true, false), Some((12, 16)));
        assert_eq!(find_from(t, "chat", 12, false, true), Some((3, 7)));
        assert_eq!(find_from(t, "chien", 0, false, false), None);
        assert_eq!(find_from("été", "É", 0, false, false), Some((0, 1)));
    }

    #[test]
    fn remplacement() {
        let mut t = String::from("Le chat. Un Chat. le CHAT");
        assert_eq!(replace_all(&mut t, "chat", "chien", false), 3);
        assert_eq!(t, "Le chien. Un chien. le chien");
        let mut t = String::from("Été été");
        assert_eq!(replace_all(&mut t, "été", "hiver", true), 1);
        assert_eq!(t, "Été hiver");
        assert_eq!(replace_all(&mut t, "", "x", true), 0);
    }

    #[test]
    fn fichiers_modifiables() {
        assert!(editable(Path::new("/a/notes.md")));
        assert!(editable(Path::new("/a/script.py")));
        assert!(editable(Path::new("/a/data.csv")));
        assert!(editable(Path::new("/a/.bashrc")));
        assert!(!editable(Path::new("/a/photo.jpg")));
        assert!(!editable(Path::new("/a/rapport.docx")));
    }
}
