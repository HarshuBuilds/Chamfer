//! Custom Chamfer theme: palette, spacing, bundled Roboto fonts, and vector icons.
//!
//! The desktop app never uses the default egui look: [`install_theme`] replaces
//! the style, loads the bundled fonts, and widgets draw icons through
//! [`paint_icon`].

use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Pos2, Rect,
    Stroke, Style, Ui, Vec2, Visuals,
};

const FONT_REGULAR: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Roboto-Regular.ttf");
const FONT_BOLD: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Roboto-Bold.ttf");

/// Background of the whole window.
pub const BG: Color32 = Color32::from_rgb(20, 22, 26);
/// Panel surface.
pub const PANEL: Color32 = Color32::from_rgb(27, 30, 36);
/// Elevated surface (cards, selected rows).
pub const SURFACE: Color32 = Color32::from_rgb(36, 40, 48);
/// Hairline border.
pub const BORDER: Color32 = Color32::from_rgb(52, 58, 68);
/// Primary text.
pub const TEXT: Color32 = Color32::from_rgb(230, 232, 236);
/// Secondary / muted text.
pub const MUTED: Color32 = Color32::from_rgb(139, 147, 161);
/// Primary accent (amber).
pub const ACCENT: Color32 = Color32::from_rgb(242, 169, 59);
/// Secondary accent (teal).
pub const ACCENT_2: Color32 = Color32::from_rgb(76, 201, 167);
/// Error / destructive.
pub const DANGER: Color32 = Color32::from_rgb(229, 72, 77);
/// Clip fills by track kind.
pub const CLIP_VIDEO: Color32 = Color32::from_rgb(61, 111, 180);
pub const CLIP_AUDIO: Color32 = Color32::from_rgb(46, 139, 120);
pub const CLIP_CAPTION: Color32 = Color32::from_rgb(176, 124, 60);
/// Agent change pulse highlight.
pub const PULSE: Color32 = Color32::from_rgb(255, 214, 102);

/// 8-pixel spacing grid.
pub const SPACING: f32 = 8.0;
/// Top bar height.
pub const TOP_BAR_HEIGHT: f32 = 46.0;
/// Panel inner padding.
pub const PANEL_PADDING: f32 = 10.0;

/// Vector icons used across the UI. They are painted from primitives, so the
/// UI carries no icon font dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    StepBack,
    StepForward,
    Start,
    End,
    Undo,
    Redo,
    Save,
    Export,
    Scissors,
    Trash,
    ZoomIn,
    ZoomOut,
    Fit,
    Media,
    Agent,
    Loop,
    SafeArea,
    Compare,
    Relink,
    Close,
}

/// Bundled font definitions (Roboto regular + bold, with egui fallbacks).
#[must_use]
pub fn font_definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "roboto-regular".into(),
        std::sync::Arc::new(FontData::from_static(FONT_REGULAR)),
    );
    fonts.font_data.insert(
        "roboto-bold".into(),
        std::sync::Arc::new(FontData::from_static(FONT_BOLD)),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "roboto-regular".into());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "roboto-regular".into());
    fonts
}

/// Install the Chamfer fonts, palette, spacing, and corner radii on `ctx`.
pub fn install_theme(ctx: &Context) {
    ctx.set_fonts(font_definitions());

    let mut style = Style {
        visuals: custom_visuals(),
        ..Default::default()
    };
    style.spacing.item_spacing = Vec2::new(SPACING, SPACING * 0.75);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.window_margin = egui::Margin::same(12);
    style.spacing.indent = 14.0;
    style.text_styles.insert(
        egui::TextStyle::Heading,
        FontId::new(18.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Body,
        FontId::new(13.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        FontId::new(13.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        FontId::new(11.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        egui::TextStyle::Monospace,
        FontId::new(12.5, FontFamily::Monospace),
    );
    ctx.all_styles_mut(|target| {
        *target = style.clone();
    });
}

/// Custom visual vocabulary; all surface colors come from the Chamfer palette.
#[must_use]
pub fn custom_visuals() -> Visuals {
    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = BG;
    visuals.faint_bg_color = SURFACE;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.selection.bg_fill = Color32::from_rgb(68, 92, 140);
    visuals.selection.stroke = Stroke::new(1.0, TEXT);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(6);

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = PANEL;
    widgets.noninteractive.weak_bg_fill = PANEL;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, MUTED);
    widgets.noninteractive.corner_radius = CornerRadius::same(5);

    widgets.inactive.bg_fill = SURFACE;
    widgets.inactive.weak_bg_fill = SURFACE;
    widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    widgets.inactive.corner_radius = CornerRadius::same(5);

    widgets.hovered.bg_fill = Color32::from_rgb(50, 56, 68);
    widgets.hovered.weak_bg_fill = Color32::from_rgb(50, 56, 68);
    widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    widgets.hovered.fg_stroke = Stroke::new(1.5, TEXT);
    widgets.hovered.corner_radius = CornerRadius::same(5);

    widgets.active.bg_fill = Color32::from_rgb(62, 70, 86);
    widgets.active.weak_bg_fill = Color32::from_rgb(62, 70, 86);
    widgets.active.bg_stroke = Stroke::new(1.5, ACCENT);
    widgets.active.fg_stroke = Stroke::new(1.5, TEXT);
    widgets.active.corner_radius = CornerRadius::same(5);

    widgets.open.bg_fill = SURFACE;
    widgets.open.weak_bg_fill = SURFACE;
    widgets.open.bg_stroke = Stroke::new(1.0, BORDER);
    widgets.open.fg_stroke = Stroke::new(1.0, TEXT);
    widgets.open.corner_radius = CornerRadius::same(5);

    visuals
}

/// Paint one vector icon centered in `rect`.
pub fn paint_icon(ui: &Ui, rect: Rect, icon: Icon, color: Color32) {
    let painter = ui.painter();
    let c = rect.center();
    let s = rect.width().min(rect.height()) * 0.5;
    let stroke = Stroke::new((s * 0.18).max(1.2), color);
    let p = |x: f32, y: f32| Pos2::new(c.x + x * s, c.y + y * s);
    match icon {
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(-0.45, -0.6), p(0.65, 0.0), p(-0.45, 0.6)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Pause => {
            painter.rect_filled(Rect::from_min_max(p(-0.5, -0.6), p(-0.12, 0.6)), 0.0, color);
            painter.rect_filled(Rect::from_min_max(p(0.12, -0.6), p(0.5, 0.6)), 0.0, color);
        }
        Icon::StepBack => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(0.55, -0.55), p(-0.25, 0.0), p(0.55, 0.55)],
                color,
                Stroke::NONE,
            ));
            painter.line_segment([p(-0.55, -0.55), p(-0.55, 0.55)], stroke);
        }
        Icon::StepForward => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(-0.55, -0.55), p(0.25, 0.0), p(-0.55, 0.55)],
                color,
                Stroke::NONE,
            ));
            painter.line_segment([p(0.55, -0.55), p(0.55, 0.55)], stroke);
        }
        Icon::Start => {
            for x in [-0.55, -0.1] {
                painter.line_segment([p(x, -0.55), p(x, 0.55)], stroke);
                painter.add(egui::Shape::convex_polygon(
                    vec![p(x, -0.55), p(x + 0.45, 0.0), p(x, 0.55)],
                    color,
                    Stroke::NONE,
                ));
            }
        }
        Icon::End => {
            for x in [0.1, 0.55] {
                painter.line_segment([p(x, -0.55), p(x, 0.55)], stroke);
                painter.add(egui::Shape::convex_polygon(
                    vec![p(x, -0.55), p(x - 0.45, 0.0), p(x, 0.55)],
                    color,
                    Stroke::NONE,
                ));
            }
        }
        Icon::Undo => {
            painter.line_segment([p(-0.55, -0.1), p(0.35, -0.1)], stroke);
            painter.line_segment([p(0.35, -0.1), p(0.35, 0.35)], stroke);
            painter.line_segment([p(-0.55, -0.1), p(-0.2, -0.45)], stroke);
            painter.line_segment([p(-0.55, -0.1), p(-0.2, 0.25)], stroke);
        }
        Icon::Redo => {
            painter.line_segment([p(0.55, -0.1), p(-0.35, -0.1)], stroke);
            painter.line_segment([p(-0.35, -0.1), p(-0.35, 0.35)], stroke);
            painter.line_segment([p(0.55, -0.1), p(0.2, -0.45)], stroke);
            painter.line_segment([p(0.55, -0.1), p(0.2, 0.25)], stroke);
        }
        Icon::Save => {
            let r = Rect::from_min_max(p(-0.55, -0.55), p(0.55, 0.55));
            painter.rect_stroke(r, CornerRadius::same(2), stroke, egui::StrokeKind::Inside);
            painter.rect_filled(
                Rect::from_min_max(p(-0.3, -0.55), p(0.3, -0.15)),
                0.0,
                color,
            );
            painter.rect_stroke(
                Rect::from_min_max(p(-0.32, 0.05), p(0.32, 0.55)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Icon::Export => {
            painter.line_segment([p(0.0, 0.1), p(0.0, -0.6)], stroke);
            painter.line_segment([p(0.0, -0.6), p(-0.3, -0.25)], stroke);
            painter.line_segment([p(0.0, -0.6), p(0.3, -0.25)], stroke);
            painter.line_segment([p(-0.55, 0.25), p(-0.55, 0.55)], stroke);
            painter.line_segment([p(-0.55, 0.55), p(0.55, 0.55)], stroke);
            painter.line_segment([p(0.55, 0.55), p(0.55, 0.25)], stroke);
        }
        Icon::Scissors => {
            painter.line_segment([p(-0.5, -0.55), p(0.45, 0.45)], stroke);
            painter.line_segment([p(0.5, -0.55), p(-0.45, 0.45)], stroke);
            painter.circle_stroke(p(-0.42, 0.5), s * 0.2, stroke);
            painter.circle_stroke(p(0.42, 0.5), s * 0.2, stroke);
        }
        Icon::Trash => {
            painter.line_segment([p(-0.55, -0.4), p(0.55, -0.4)], stroke);
            painter.rect_stroke(
                Rect::from_min_max(p(-0.38, -0.4), p(0.38, 0.55)),
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.line_segment([p(-0.18, -0.4), p(-0.18, -0.6)], stroke);
            painter.line_segment([p(0.18, -0.4), p(0.18, -0.6)], stroke);
            painter.line_segment([p(-0.12, -0.15), p(-0.12, 0.3)], stroke);
            painter.line_segment([p(0.12, -0.15), p(0.12, 0.3)], stroke);
        }
        Icon::ZoomIn | Icon::ZoomOut => {
            painter.circle_stroke(p(-0.1, -0.1), s * 0.42, stroke);
            painter.line_segment([p(0.25, 0.25), p(0.6, 0.6)], stroke);
            painter.line_segment([p(-0.38, -0.1), p(0.18, -0.1)], stroke);
            if icon == Icon::ZoomIn {
                painter.line_segment([p(-0.1, -0.38), p(-0.1, 0.18)], stroke);
            }
        }
        Icon::Fit => {
            painter.line_segment([p(-0.55, -0.2), p(-0.55, 0.2)], stroke);
            painter.line_segment([p(0.55, -0.2), p(0.55, 0.2)], stroke);
            painter.line_segment([p(-0.45, 0.0), p(0.45, 0.0)], stroke);
        }
        Icon::Media => {
            painter.rect_stroke(
                Rect::from_min_max(p(-0.6, -0.45), p(0.6, 0.45)),
                CornerRadius::same(3),
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.add(egui::Shape::convex_polygon(
                vec![p(-0.15, -0.22), p(0.3, 0.0), p(-0.15, 0.22)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Agent => {
            painter.circle_stroke(p(0.0, -0.15), s * 0.42, stroke);
            painter.line_segment([p(-0.25, -0.15), p(-0.1, -0.15)], stroke);
            painter.line_segment([p(0.1, -0.15), p(0.25, -0.15)], stroke);
            painter.line_segment([p(-0.45, 0.55), p(0.45, 0.55)], stroke);
        }
        Icon::Loop => {
            painter.circle_stroke(c, s * 0.52, stroke);
            painter.line_segment([p(-0.2, -0.62), p(0.05, -0.45)], stroke);
            painter.line_segment([p(0.05, -0.45), p(-0.2, -0.28)], stroke);
        }
        Icon::SafeArea => {
            painter.rect_stroke(
                Rect::from_min_max(p(-0.55, -0.55), p(0.55, 0.55)),
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                Rect::from_min_max(p(-0.32, -0.32), p(0.32, 0.32)),
                CornerRadius::same(2),
                Stroke::new(stroke.width * 0.8, color),
                egui::StrokeKind::Inside,
            );
        }
        Icon::Compare => {
            let left = Rect::from_min_max(p(-0.55, -0.5), p(-0.05, 0.5));
            let right = Rect::from_min_max(p(0.05, -0.5), p(0.55, 0.5));
            painter.rect_filled(left, CornerRadius::same(2), color);
            painter.rect_stroke(
                right,
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Icon::Relink => {
            painter.circle_stroke(p(-0.3, 0.1), s * 0.3, stroke);
            painter.circle_stroke(p(0.3, -0.1), s * 0.3, stroke);
            painter.line_segment([p(-0.05, 0.0), p(0.05, -0.02)], stroke);
        }
        Icon::Close => {
            painter.line_segment([p(-0.5, -0.5), p(0.5, 0.5)], stroke);
            painter.line_segment([p(0.5, -0.5), p(-0.5, 0.5)], stroke);
        }
    }
}

/// Paint an icon button and return its click response.
pub fn icon_button(ui: &mut Ui, icon: Icon, tooltip: &str, active: bool) -> egui::Response {
    let size = Vec2::new(28.0, 26.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let color = if active {
        ACCENT
    } else if response.hovered() {
        TEXT
    } else {
        MUTED
    };
    if response.hovered() || active {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(5), SURFACE);
    }
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
    paint_icon(ui, icon_rect, icon, color);
    response.on_hover_text(tooltip)
}
