//! Boîtes de dialogue au style de GNOME (AdwAlertDialog) : la fenêtre s'assombrit,
//! une carte arrondie apparaît au centre avec un titre, un texte et des boutons côte
//! à côte sur toute la largeur. Le bouton d'une action irréversible est rouge, celui
//! de l'action proposée prend la couleur d'accent.
//!
//! Échap choisit le bouton d'annulation, Entrée le bouton par défaut.

use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, FontId, Key, Rect, Sense, Vec2};

use crate::theme::Palette;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Look {
    Normal,
    /// Action proposée (couleur d'accent)
    Suggested,
    /// Action irréversible (rouge)
    Destructive,
}

pub struct Alert<'a> {
    pub id: &'a str,
    pub heading: &'a str,
    pub body: &'a str,
    pub buttons: &'a [(&'a str, Look)],
    /// Bouton choisi par Échap
    pub cancel: usize,
    /// Bouton choisi par Entrée
    pub default: Option<usize>,
}

const WIDTH: f32 = 340.0;

/// Rouge de GNOME pour les actions destructives
fn red(dark: bool) -> Color32 {
    if dark {
        Color32::from_rgb(0xc0, 0x1c, 0x28)
    } else {
        Color32::from_rgb(0xe0, 0x1b, 0x24)
    }
}

/// Fond des boîtes de dialogue d'Adwaita
fn card_fill(pal: &Palette) -> Color32 {
    if pal.dark {
        Color32::from_rgb(0x36, 0x36, 0x3a)
    } else {
        Color32::from_rgb(0xfa, 0xfa, 0xfb)
    }
}

/// Texte centré sur plusieurs lignes ; `bold` épaissit le trait (deux passages
/// décalés d'un demi-pixel), ce qui garde la police du système
fn centered(ui: &mut egui::Ui, text: &str, size: f32, color: Color32, bold: bool) {
    let mut job = egui::text::LayoutJob::simple(text.to_string(), FontId::proportional(size), color, WIDTH);
    job.halign = Align::Center;
    let galley = ui.fonts(|f| f.layout_job(job));
    let (rect, _) = ui.allocate_exact_size(vec2(WIDTH, galley.size().y), Sense::hover());
    let pos = pos2(rect.center().x, rect.top());
    if bold {
        let dx = 0.55 / ui.ctx().pixels_per_point().max(1.0);
        ui.painter().galley(pos + vec2(dx, 0.0), galley.clone(), color);
    }
    ui.painter().galley(pos, galley, color);
}

/// Affiche la boîte de dialogue ; renvoie le numéro du bouton choisi.
/// `content` ajoute des éléments sous le texte (champ de saisie…).
pub fn alert(ctx: &egui::Context, pal: &Palette, a: &Alert, content: impl FnOnce(&mut egui::Ui)) -> Option<usize> {
    let mut chosen = None;
    let screen = ctx.screen_rect();

    // Voile : assombrit la fenêtre et retient les clics destinés à ce qui est dessous
    egui::Area::new(egui::Id::new(a.id).with("voile"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let veil = Color32::from_black_alpha(if pal.dark { 120 } else { 80 });
            ui.painter().rect_filled(screen, pal.radius * 2.0, veil);
            ui.allocate_rect(screen, Sense::click_and_drag());
        });

    let body_size = ctx.style().text_styles.get(&egui::TextStyle::Body).map(|f| f.size).unwrap_or(14.0);
    let text = pal.text;
    let card = egui::Area::new(egui::Id::new(a.id))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            egui::Frame::none()
                .fill(card_fill(pal))
                .rounding(18.0)
                .shadow(egui::epaint::Shadow {
                    offset: vec2(0.0, 8.0),
                    blur: 32.0,
                    spread: 0.0,
                    color: Color32::from_black_alpha(if pal.dark { 140 } else { 60 }),
                })
                .stroke(egui::Stroke::new(1.0_f32, if pal.dark { Color32::from_white_alpha(18) } else { Color32::from_black_alpha(20) }))
                .inner_margin(egui::Margin { left: 24.0, right: 24.0, top: 30.0, bottom: 24.0 })
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    ui.spacing_mut().item_spacing = vec2(12.0, 0.0);
                    centered(ui, a.heading, body_size * 1.4, text, true);
                    if !a.body.is_empty() {
                        ui.add_space(10.0);
                        centered(ui, a.body, body_size, text.gamma_multiply(0.82), false);
                    }
                    ui.add_space(14.0);
                    ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                    content(ui);
                    ui.add_space(10.0);

                    // Boutons côte à côte, de même largeur ; empilés sur toute la
                    // largeur si un libellé ne tient pas (comme AdwAlertDialog)
                    let n = a.buttons.len().max(1) as f32;
                    let gap = 12.0;
                    let w = (WIDTH - gap * (n - 1.0)) / n;
                    let font = FontId::proportional(body_size);
                    let widest = a
                        .buttons
                        .iter()
                        .map(|(l, _)| ui.fonts(|f| f.layout_no_wrap(l.to_string(), font.clone(), text).size().x))
                        .fold(0.0_f32, f32::max);
                    let stacked = widest + 24.0 > w;
                    let (bw, rows) = if stacked { (WIDTH, n) } else { (w, 1.0) };
                    let (row, _) = ui.allocate_exact_size(vec2(WIDTH, 40.0 * rows + 8.0 * (rows - 1.0)), Sense::hover());
                    for (i, (label, look)) in a.buttons.iter().enumerate() {
                        let at = if stacked { vec2(0.0, i as f32 * 48.0) } else { vec2(i as f32 * (w + gap), 0.0) };
                        let r = Rect::from_min_size(row.min + at, vec2(bw, 40.0));
                        let resp = ui.interact(r, ui.id().with(("bouton", i)), Sense::click());
                        let (fill, fg) = match look {
                            Look::Normal => (text.gamma_multiply(0.10), text),
                            Look::Suggested => (pal.accent, Color32::WHITE),
                            Look::Destructive => (red(pal.dark), Color32::WHITE),
                        };
                        let fill = if resp.is_pointer_button_down_on() {
                            fill.gamma_multiply(0.80)
                        } else if resp.hovered() {
                            match look {
                                Look::Normal => text.gamma_multiply(0.16),
                                _ => fill.gamma_multiply(0.90),
                            }
                        } else {
                            fill
                        };
                        ui.painter().rect_filled(r, 10.0, fill);
                        let g = ui.fonts(|f| f.layout_no_wrap(label.to_string(), font.clone(), fg));
                        let p = r.center() - g.size() / 2.0;
                        ui.painter().galley(p + vec2(0.5 / ui.ctx().pixels_per_point().max(1.0), 0.0), g.clone(), fg);
                        ui.painter().galley(p, g, fg);
                        if resp.clicked() {
                            chosen = Some(i);
                        }
                    }
                });
        });
    // La carte reste au-dessus du voile
    ctx.move_to_top(card.response.layer_id);

    if chosen.is_none() {
        let (esc, enter) = ctx.input(|i| (i.key_pressed(Key::Escape), i.key_pressed(Key::Enter)));
        if esc {
            chosen = Some(a.cancel);
        } else if enter {
            chosen = a.default;
        }
    }
    chosen
}

/// Champ de saisie pleine largeur pour `Alert` (renommer…)
pub fn entry(ui: &mut egui::Ui, text: &mut String, focus: &mut bool, hint: &str) -> egui::Response {
    let r = ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(hint)
            .desired_width(WIDTH)
            .margin(Vec2::new(10.0, 8.0)),
    );
    if *focus {
        r.request_focus();
        *focus = false;
    }
    r
}
