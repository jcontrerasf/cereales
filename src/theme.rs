//! Tema visual (oscuro, esquinas redondeadas, acento azul) e íconos Phosphor, más
//! widgets pequeños reutilizables: botones de ícono, toggles, controles segmentados y chips.

use egui::{
    Color32, CornerRadius, FontFamily, FontId, Response, RichText, Shadow, Stroke, Ui, vec2,
};

pub use egui_phosphor::regular as icon;

pub const BG: Color32 = Color32::from_rgb(0x0e, 0x10, 0x14);
pub const SURFACE: Color32 = Color32::from_rgb(0x16, 0x19, 0x20);
pub const SURFACE2: Color32 = Color32::from_rgb(0x1e, 0x22, 0x2b);
pub const HOVER: Color32 = Color32::from_rgb(0x27, 0x2c, 0x37);
pub const BORDER: Color32 = Color32::from_rgb(0x23, 0x28, 0x32);
pub const LOG_BG: Color32 = Color32::from_rgb(0x0a, 0x0c, 0x10);
pub const TEXT: Color32 = Color32::from_rgb(0xd9, 0xde, 0xe7);
pub const MUTED: Color32 = Color32::from_rgb(0x87, 0x8f, 0x9f);
pub const ACCENT: Color32 = Color32::from_rgb(0x5b, 0x8c, 0xff);
pub const GREEN: Color32 = Color32::from_rgb(0x4a, 0xde, 0x80);
pub const YELLOW: Color32 = Color32::from_rgb(0xfa, 0xcc, 0x15);
pub const RED: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);
pub const CYAN: Color32 = Color32::from_rgb(0x67, 0xc8, 0xf0);

pub const RADIUS: u8 = 7;
const FILL_FAMILY: &str = "phosphor-fill";

pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    egui_phosphor::add_font_bytes_as_family(
        &mut fonts,
        FILL_FAMILY,
        egui_phosphor::bytes::fill::FONT,
    );
    // Íconos también disponibles junto a texto monoespaciado.
    if let Some(mono) = fonts.families.get_mut(&FontFamily::Monospace) {
        mono.push("phosphor".into());
    }
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        use egui::TextStyle::*;
        s.text_styles.insert(Body, FontId::proportional(13.5));
        s.text_styles.insert(Button, FontId::proportional(13.5));
        s.text_styles.insert(Small, FontId::proportional(11.5));
        s.text_styles.insert(Heading, FontId::proportional(17.0));
        s.text_styles.insert(Monospace, FontId::monospace(13.0));

        let sp = &mut s.spacing;
        sp.item_spacing = vec2(8.0, 6.0);
        sp.button_padding = vec2(10.0, 5.0);
        sp.interact_size = vec2(28.0, 28.0);
        sp.combo_height = 320.0;
        sp.menu_margin = egui::Margin::same(6);
        sp.scroll.floating = true;
        sp.scroll.bar_width = 8.0;

        let v = &mut s.visuals;
        v.dark_mode = true;
        v.panel_fill = BG;
        v.window_fill = SURFACE;
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(8);
        v.window_shadow = Shadow {
            offset: [0, 6],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(110),
        };
        v.popup_shadow = Shadow {
            offset: [0, 4],
            blur: 16,
            spread: 0,
            color: Color32::from_black_alpha(100),
        };
        v.extreme_bg_color = LOG_BG;
        v.faint_bg_color = SURFACE;
        v.text_edit_bg_color = Some(SURFACE2);
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.warn_fg_color = YELLOW;
        v.error_fg_color = RED;
        v.override_text_color = None;

        let r = CornerRadius::same(RADIUS);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = SURFACE;
        w.noninteractive.weak_bg_fill = SURFACE;
        w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        w.noninteractive.corner_radius = r;
        for (wv, fill) in [
            (&mut w.inactive, SURFACE2),
            (&mut w.hovered, HOVER),
            (&mut w.active, HOVER),
            (&mut w.open, HOVER),
        ] {
            wv.bg_fill = fill;
            wv.weak_bg_fill = fill;
            wv.corner_radius = r;
            wv.expansion = 0.0;
        }
        w.inactive.bg_stroke = Stroke::NONE;
        w.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        w.hovered.bg_stroke = Stroke::new(1.0, BORDER.gamma_multiply(1.8));
        w.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
        w.active.bg_stroke = Stroke::new(1.0, ACCENT);
        w.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
        w.open.bg_stroke = Stroke::new(1.0, ACCENT.gamma_multiply(0.7));
        w.open.fg_stroke = Stroke::new(1.0, TEXT);
    });
}

/// Punto relleno (ícono Phosphor "fill") para estados.
pub fn dot(color: Color32, size: f32) -> RichText {
    RichText::new(egui_phosphor::fill::CIRCLE)
        .family(FontFamily::Name(FILL_FAMILY.into()))
        .size(size)
        .color(color)
}

pub fn fill_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FILL_FAMILY.into()))
}

/// Botón sólo-ícono sin marco salvo al pasar el mouse.
pub fn icon_btn(ui: &mut Ui, ic: &str, hover: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(ic).size(16.0).color(MUTED))
            .frame_when_inactive(false)
            .min_size(vec2(28.0, 28.0)),
    )
    .on_hover_text(hover)
}

/// Toggle sólo-ícono: con fondo de acento suave cuando está activo.
pub fn icon_toggle(ui: &mut Ui, on: &mut bool, ic: &str, hover: &str) -> Response {
    let mut r = icon_toggle_color(ui, *on, ic, hover, ACCENT);
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    r
}

pub fn icon_toggle_color(ui: &mut Ui, on: bool, ic: &str, hover: &str, color: Color32) -> Response {
    let (fg, fill) = if on {
        (color, color.gamma_multiply(0.18))
    } else {
        (MUTED, Color32::TRANSPARENT)
    };
    ui.add(
        egui::Button::new(RichText::new(ic).size(16.0).color(fg))
            .fill(fill)
            .frame_when_inactive(on)
            .min_size(vec2(28.0, 28.0)),
    )
    .on_hover_text(hover)
}

/// Botón principal con color de fondo (Iniciar / Detener / Nuevo).
pub fn solid_btn(ui: &mut Ui, ic: &str, text: &str, color: Color32) -> Response {
    let label = if text.is_empty() {
        ic.to_string()
    } else {
        format!("{ic}  {text}")
    };
    ui.add(
        egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
            .fill(color)
            .min_size(vec2(28.0, 28.0)),
    )
}

/// Control segmentado de íconos. Devuelve true si cambió.
pub fn segmented<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    items: &[(T, &str, &str)],
) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(SURFACE2)
        .corner_radius(CornerRadius::same(RADIUS + 1))
        .inner_margin(2)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (v, ic, hover) in items {
                    let sel = *value == *v;
                    let (fg, fill) = if sel {
                        (Color32::WHITE, ACCENT.gamma_multiply(0.85))
                    } else {
                        (MUTED, Color32::TRANSPARENT)
                    };
                    let r = ui
                        .add(
                            egui::Button::new(RichText::new(*ic).size(15.0).color(fg))
                                .fill(fill)
                                .frame_when_inactive(sel)
                                .min_size(vec2(30.0, 24.0)),
                        )
                        .on_hover_text(*hover);
                    if r.clicked() && !sel {
                        *value = *v;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Chip de texto pequeño con fondo.
pub fn chip(ui: &mut Ui, text: RichText, fill: Color32) -> Response {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| ui.label(text))
        .response
}

/// Tarjeta (superficie redondeada).
pub fn card(fill: Color32) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(RADIUS + 2))
        .inner_margin(8)
}

pub fn vsep(ui: &mut Ui) {
    let h = 18.0;
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, h), egui::Sense::hover());
    ui.painter().vline(
        rect.center().x,
        rect.y_range(),
        Stroke::new(1.0, BORDER.gamma_multiply(1.6)),
    );
}
