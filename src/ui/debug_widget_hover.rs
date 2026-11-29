//! #511 measurement aid: default-off, release-safe hit/text overlay.
//!
//! This is **not** a hit-area layout fix. When [`is_enabled`] is false (the
//! default), no painting or logging runs and layout is unchanged.

use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, Response, Stroke, StrokeKind, Ui,
};

/// Environment variable that enables the overlay.
pub const ENV_VAR: &str = "MISTTERM_DEBUG_WIDGET_HOVER";

/// Magenta: top-level menu `interact_rect` / hit box.
const COLOR_MENU_HIT: Color32 = Color32::from_rgb(255, 64, 160);
/// Cyan: equivalent text bounds inside the same menu button.
const COLOR_MENU_TEXT: Color32 = Color32::from_rgb(0, 220, 255);
/// Gold: hovered interactive `interact_rect` anywhere else (sidebar, + New, …).
const COLOR_HOVER_HIT: Color32 = Color32::from_rgb(255, 200, 0);

/// True only for a clear on-value: `1`, `true`, `yes`, or `on` (ASCII case-insensitive).
/// Unset, empty, `0`, `false`, and anything else stay off.
pub fn is_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var(ENV_VAR)
            .ok()
            .is_some_and(|raw| is_enabled_value(&raw))
    })
}

fn is_enabled_value(raw: &str) -> bool {
    let v = raw.trim();
    v == "1"
        || v.eq_ignore_ascii_case("true")
        || v.eq_ignore_ascii_case("yes")
        || v.eq_ignore_ascii_case("on")
}

/// Log scale / window state once, and optionally enable egui's debug-only hover
/// highlight in debug builds. The release measurement path does not depend on
/// `set_debug_on_hover` (it does not exist in egui 0.37 release builds).
pub fn init_and_log(ctx: &egui::Context) {
    if !is_enabled() {
        return;
    }
    #[cfg(debug_assertions)]
    ctx.set_debug_on_hover(true);

    let ppp = ctx.pixels_per_point();
    let (native, maximized, inner) = ctx.input(|i| {
        let vp = i.viewport();
        (vp.native_pixels_per_point, vp.maximized, vp.inner_rect)
    });
    log::info!(
        "{ENV_VAR}: pixels_per_point={ppp:.4} native_pixels_per_point={native:?} maximized={maximized:?} inner_rect={inner:?}"
    );
}

/// Stroke each top-level in-window menu button's hit rect and equivalent text
/// bounds. Does not allocate or change the button's layout.
pub fn stroke_top_level_menu_button(
    ui: &Ui,
    response: &Response,
    text: &str,
    font_size: f32,
) {
    if !is_enabled() {
        return;
    }
    let hit = if response.interact_rect.is_positive() {
        response.interact_rect
    } else {
        response.rect
    };
    if !hit.is_positive() {
        return;
    }

    let pad = ui.spacing().button_padding;
    let font_id = FontId::proportional(font_size);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font_id, COLOR_MENU_TEXT);
    let text_pos = Pos2::new(hit.min.x + pad.x, hit.center().y - galley.size().y * 0.5);
    let text_rect = Rect::from_min_size(text_pos, galley.size());
    let delta = hit.min.x - text_rect.min.x;

    let painter = ui.ctx().debug_painter();
    painter.rect_stroke(hit, 0.0, Stroke::new(1.5, COLOR_MENU_HIT), StrokeKind::Outside);
    painter.rect_stroke(
        text_rect,
        0.0,
        Stroke::new(1.5, COLOR_MENU_TEXT),
        StrokeKind::Outside,
    );
    painter.debug_text(
        hit.min,
        Align2::LEFT_BOTTOM,
        COLOR_MENU_HIT,
        format!(
            "{text}  hit_left={:.1}  text_left={:.1}  hit-text={:+.1}",
            hit.min.x,
            text_rect.min.x,
            delta
        ),
    );
}

/// Stroke hovered interactive rects from the last pass (sidebar, + New, etc.)
/// and a small HUD with `pixels_per_point` / maximized. One-frame stale is
/// acceptable for measurement. Call after the frame's widgets have been shown.
pub fn paint_hover_and_hud(ctx: &egui::Context) {
    if !is_enabled() {
        return;
    }
    ctx.request_repaint();

    let painter = ctx.debug_painter();
    let ppp = ctx.pixels_per_point();
    let (native, maximized, pointer) = ctx.input(|i| {
        let vp = i.viewport();
        (vp.native_pixels_per_point, vp.maximized, i.pointer.hover_pos())
    });
    let native_s = native.map(|v| format!("{v:.4}")).unwrap_or_else(|| "?".into());
    let max_s = maximized
        .map(|v| if v { "maximized" } else { "restored" })
        .unwrap_or("unknown");

    let screen = ctx.viewport_rect();
    if screen.is_positive() {
        painter.debug_text(
            Pos2::new(screen.max.x - 8.0, screen.min.y + 4.0),
            Align2::RIGHT_TOP,
            COLOR_HOVER_HIT,
            format!(
                "{ENV_VAR}\n\
                 ppp={ppp:.4}  native={native_s}  {max_s}\n\
                 magenta=menu hit   cyan=menu text   gold=hovered interact\n\
                 values are logical points"
            ),
        );
    }

    let Some(pos) = pointer else {
        return;
    };
    let mut hovered: Vec<Rect> = ctx
        .interactive_rects_last_pass()
        .into_iter()
        .filter(|r| r.is_positive() && r.contains(pos))
        .collect();
    hovered.sort_by(|a, b| {
        a.area()
            .partial_cmp(&b.area())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (i, rect) in hovered.iter().enumerate() {
        let stroke_w = if i == 0 { 2.0 } else { 1.0 };
        painter.rect_stroke(
            *rect,
            0.0,
            Stroke::new(stroke_w, COLOR_HOVER_HIT),
            StrokeKind::Outside,
        );
        if i == 0 {
            painter.debug_text(
                rect.min,
                Align2::LEFT_TOP,
                COLOR_HOVER_HIT,
                format!(
                    "hovered hit  left={:.1}  top={:.1}  {}×{}",
                    rect.min.x,
                    rect.min.y,
                    rect.width() as i32,
                    rect.height() as i32
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_enabled_value;

    #[test]
    fn on_values() {
        for v in ["1", "true", "TRUE", "True", "yes", "YES", "on", "On", " 1 "] {
            assert!(is_enabled_value(v), "{v:?} should be on");
        }
    }

    #[test]
    fn off_values() {
        for v in ["", "0", "false", "FALSE", "no", "off", "2", "maybe"] {
            assert!(!is_enabled_value(v), "{v:?} should be off");
        }
    }
}
