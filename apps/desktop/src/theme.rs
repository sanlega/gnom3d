//! GNOM3D visual system. The only place colours, type sizes, spacing and shared widgets live.
//! Rules and rationale: STYLE.md. Panels call these helpers; they never pick raw colours.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Response, RichText, Sense, Stroke, TextStyle, Ui};

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

// Values shared with the DMX-GNOME design system (ios/DMXgnome/DesignSystem/Tokens.swift), so the
// simulator and the console read as one product. Change them there first.

// Surfaces, darkest to lightest. The 3D view is the brightest thing on screen; chrome stays quiet.
pub const BG: Color32 = rgb(0x0e, 0x0e, 0x10);
pub const SURFACE: Color32 = rgb(0x1a, 0x1a, 0x1d);
pub const RAISED: Color32 = rgb(0x24, 0x24, 0x28);
pub const HOVER: Color32 = rgb(0x2e, 0x2e, 0x33);
/// Recessed fields: segmented-control tracks, DMX value cells.
pub const WELL: Color32 = rgb(0x0e, 0x0e, 0x10);
/// White at 8 % over SURFACE (DMX-GNOME `stroke`); `BORDER_STRONG` is 16 %.
pub const BORDER: Color32 = rgb(0x2c, 0x2c, 0x30);
pub const BORDER_STRONG: Color32 = rgb(0x3e, 0x3e, 0x43);

// Text.
pub const TEXT: Color32 = rgb(0xf4, 0xf4, 0xf6);
pub const MUTED: Color32 = rgb(0x9a, 0x9a, 0xa3);
pub const FAINT: Color32 = rgb(0x62, 0x62, 0x6b);

// Meaning. Accent (DMX-GNOME orange) = the one main action, the active choice and "on"; never decoration.
pub const ACCENT: Color32 = rgb(0xeb, 0x60, 0x1a);
pub const ON_ACCENT: Color32 = rgb(0xff, 0xff, 0xff);
pub const SUCCESS: Color32 = rgb(0x34, 0xd2, 0x7a);
pub const WARN: Color32 = rgb(0xff, 0xb0, 0x20);
pub const DANGER: Color32 = rgb(0xff, 0x45, 0x3a);
pub const INFO: Color32 = rgb(0x4c, 0x8d, 0xff);

/// Viewport overlays (gizmo highlight, measure): must read on top of any lighting.
pub const OVERLAY: Color32 = rgb(0xff, 0xdc, 0x50);

/// Controls (DMX-GNOME `Radius.s`). Cards, windows and menus use `RADIUS_CARD` (`Radius.m`).
pub const RADIUS: u8 = 6;
pub const RADIUS_CARD: u8 = 10;
/// Width of the label column in property grids.
pub const LABEL_W: f32 = 92.0;
/// Height of the main action button.
pub const PRIMARY_H: f32 = 30.0;

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
            (TextStyle::Heading, FontId::new(15.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace)),
        ]
        .into();
        let sp = &mut s.spacing;
        sp.item_spacing = egui::vec2(8.0, 6.0);
        sp.button_padding = egui::vec2(10.0, 4.0);
        sp.interact_size.y = 24.0;
        sp.slider_width = 150.0;
        sp.indent = 12.0;
        sp.window_margin = Margin::same(12);
        sp.menu_margin = Margin::same(6);

        let v = &mut s.visuals;
        v.dark_mode = true;
        v.panel_fill = BG;
        v.window_fill = SURFACE;
        v.faint_bg_color = SURFACE;
        v.extreme_bg_color = WELL;
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.window_corner_radius = CornerRadius::same(RADIUS_CARD);
        v.menu_corner_radius = CornerRadius::same(RADIUS_CARD);
        v.selection.bg_fill = ACCENT.gamma_multiply(0.28);
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.hyperlink_color = ACCENT;
        v.warn_fg_color = WARN;
        v.error_fg_color = DANGER;
        v.weak_text_color = Some(MUTED);
        v.slider_trailing_fill = true;
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = SURFACE;
        w.noninteractive.weak_bg_fill = SURFACE;
        w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        for (st, bg, fg) in
            [(&mut w.inactive, RAISED, TEXT), (&mut w.hovered, HOVER, TEXT), (&mut w.active, HOVER, TEXT), (&mut w.open, RAISED, TEXT)]
        {
            st.bg_fill = bg;
            st.weak_bg_fill = bg;
            st.bg_stroke = Stroke::NONE;
            st.fg_stroke = Stroke::new(1.0, fg);
            st.corner_radius = CornerRadius::same(RADIUS);
            st.expansion = 0.0;
        }
        w.noninteractive.corner_radius = CornerRadius::same(RADIUS);
        w.active.bg_stroke = Stroke::new(1.0, ACCENT);
        w.hovered.bg_stroke = Stroke::new(1.0, BORDER_STRONG);
    });
}

/// Panel title with an optional one-line subtitle.
pub fn title(ui: &mut Ui, text: &str, subtitle: Option<&str>) {
    ui.add_space(2.0);
    ui.label(RichText::new(text).size(15.0).strong().color(TEXT));
    if let Some(s) = subtitle {
        ui.label(RichText::new(s).color(MUTED));
    }
    ui.add_space(4.0);
}

/// Collapsible section with a small upper-case header; open state is remembered per title.
pub fn section(ui: &mut Ui, title: &str, open: bool, add: impl FnOnce(&mut Ui)) {
    ui.add_space(2.0);
    egui::CollapsingHeader::new(RichText::new(title.to_uppercase()).size(11.0).strong().color(MUTED))
        .id_salt(("section", title))
        .default_open(open)
        .show(ui, |ui| {
            ui.add_space(2.0);
            add(ui);
            ui.add_space(4.0);
        });
}

/// Two-column property grid: muted labels on the left, controls on the right.
pub fn props(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::Grid::new(id).num_columns(2).min_col_width(LABEL_W).spacing([10.0, 6.0]).show(ui, add);
}

/// One row of a `props` grid.
pub fn prop<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.label(RichText::new(label).color(MUTED));
    let r = ui.horizontal(add).inner;
    ui.end_row();
    r
}

/// The single main action of a panel or window. One per view.
pub fn primary(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(RichText::new(text).strong().color(ON_ACCENT)).fill(ACCENT))
}

/// Full-width main action.
pub fn primary_wide(ui: &mut Ui, text: &str) -> Response {
    let b = egui::Button::new(RichText::new(text).strong().color(ON_ACCENT)).fill(ACCENT);
    ui.add_sized([ui.available_width(), PRIMARY_H], b)
}

/// Destructive action: red text on a faint red fill (DMX-GNOME `danger` button).
pub fn danger(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(RichText::new(text).color(DANGER)).fill(DANGER.gamma_multiply(0.12)))
}

/// Secondary explanation under a control.
pub fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).small().color(FAINT));
}

pub fn warn(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(WARN));
}

/// Main navigation (workspaces): the active tab is filled with the accent, like DMX-GNOME's tabs.
pub fn tabs<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str, &str)]) -> bool {
    choice(ui, value, options, true)
}

/// Secondary choice (tool, view, filter): neutral, so the accent stays for navigation and actions.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str, &str)]) -> bool {
    choice(ui, value, options, false)
}

fn choice<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str, &str)], accent: bool) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(WELL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(RADIUS + 2))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().button_padding = egui::vec2(10.0, 3.0);
            ui.horizontal(|ui| {
                for &(v, label, tip) in options {
                    let on = *value == v;
                    let (fill, fg) = match (on, accent) {
                        (true, true) => (ACCENT, ON_ACCENT),
                        (true, false) => (HOVER, TEXT),
                        _ => (Color32::TRANSPARENT, MUTED),
                    };
                    let text = RichText::new(label).color(fg);
                    let mut r = ui.add(egui::Button::new(if on { text.strong() } else { text }).fill(fill));
                    if !tip.is_empty() {
                        r = r.on_hover_text(tip);
                    }
                    if r.clicked() && !on {
                        *value = v;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// On/off toggle that reads as a state, not an action (accent outline when on).
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let text = if *on { RichText::new(label).color(ACCENT) } else { RichText::new(label).color(MUTED) };
    let b = egui::Button::new(text).fill(if *on { ACCENT.gamma_multiply(0.16) } else { RAISED }).stroke(if *on {
        Stroke::new(1.5, ACCENT)
    } else {
        Stroke::NONE
    });
    let r = ui.add(b);
    if r.clicked() {
        *on = !*on;
    }
    r
}

/// Colour chip (linear 0..1 RGB shown as-is); name in the tooltip.
pub fn swatch(ui: &mut Ui, c: [f32; 3], name: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), Sense::click());
    let col = Color32::from_rgb((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8);
    let p = ui.painter();
    p.rect_filled(rect.shrink(2.0), CornerRadius::same(RADIUS), col);
    if r.hovered() {
        p.rect_stroke(rect, CornerRadius::same(RADIUS + 1), Stroke::new(1.5, TEXT), egui::StrokeKind::Inside);
    }
    r.on_hover_text(name)
}

/// Small rounded status label.
pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(8, 1))
        .show(ui, |ui| ui.label(RichText::new(text).small().strong().color(color)))
        .response
}

/// What an empty panel says: what is missing and the next step.
pub fn empty(ui: &mut Ui, title: &str, next: &str) {
    ui.add_space(12.0);
    ui.label(RichText::new(title).strong().color(TEXT));
    hint(ui, next);
    ui.add_space(8.0);
}

/// Strip that holds a toolbar or a panel header.
pub fn bar<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new().fill(SURFACE).inner_margin(Margin::symmetric(8, 5)).show(ui, add).inner
}

/// Status text colour from its prefix ("Error:" / "Warning:").
pub fn status_color(text: &str) -> Color32 {
    if text.starts_with("Error") {
        DANGER
    } else if text.starts_with("Aviso") || text.starts_with("Warning") {
        WARN
    } else {
        MUTED
    }
}

/// Colour presets: name, what is sent (linear emitter levels) and the chip colour (DMX-GNOME `DS.Light`).
pub const LIGHT_PRESETS: [(&str, [f32; 3], [f32; 3]); 9] = [
    ("Red", [1.0, 0.0, 0.0], [1.0, 0.176, 0.176]),
    ("Amber", [1.0, 0.5, 0.05], [1.0, 0.69, 0.0]),
    ("Yellow", [1.0, 0.9, 0.0], [1.0, 0.88, 0.2]),
    ("Green", [0.0, 1.0, 0.1], [0.133, 0.878, 0.29]),
    ("Cyan", [0.0, 0.8, 1.0], [0.1, 0.8, 1.0]),
    ("Blue", [0.0, 0.2, 1.0], [0.122, 0.42, 1.0]),
    ("Magenta", [1.0, 0.0, 0.7], [1.0, 0.2, 0.75]),
    ("Lavender", [0.6, 0.4, 1.0], [0.6, 0.45, 1.0]),
    ("White", [1.0, 1.0, 1.0], [0.96, 0.96, 0.96]),
];

/// 0..1 slider shown as a percentage (DMX-GNOME shows levels as % or 000–255, never 0.70).
pub fn percent(v: &mut f32) -> egui::Slider<'_> {
    egui::Slider::new(v, 0.0..=1.0)
        .custom_formatter(|v, _| format!("{:.0} %", v * 100.0))
        .custom_parser(|t| t.trim().trim_end_matches('%').trim().replace(',', ".").parse::<f64>().ok().map(|v| v / 100.0))
}
