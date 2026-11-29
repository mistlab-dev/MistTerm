//! #511 measurement aid: default-off, release-safe hit/text overlay.
//!
//! This is **not** a hit-area layout fix. When [`is_enabled`] is false (the
//! default), no painting or logging runs and layout is unchanged.
//!
//! The cyan box and `text_left` / `hit-text` come from the galley already
//! submitted to egui's graphics layer by `menu_button`, not from a
//! `hit + button_padding` reconstruction.

use eframe::egui::{
    self, Align2, Color32, Pos2, Rect, Response, Shape, Stroke, StrokeKind, Ui,
};

/// Environment variable that enables the overlay.
pub const ENV_VAR: &str = "MISTTERM_DEBUG_WIDGET_HOVER";

/// Magenta: top-level menu `interact_rect` / hit box.
const COLOR_MENU_HIT: Color32 = Color32::from_rgb(255, 64, 160);
/// Cyan: already-painted galley bounds of the menu button title.
const COLOR_MENU_TEXT: Color32 = Color32::from_rgb(0, 220, 255);
/// Gold: hovered interactive `interact_rect` anywhere else (sidebar, + New, …).
const COLOR_HOVER_HIT: Color32 = Color32::from_rgb(255, 200, 0);

/// Vertical slack when deciding whether a painted galley sits on the same row
/// as the menu button hit rect.
const TEXT_MATCH_MAX_Y_SLACK: f32 = 8.0;
/// Horizontal gap beyond which a same-title galley is not "near" this button.
/// Wide enough for the ~70–80 px Windows offset reported in #511.
const TEXT_MATCH_MAX_X_GAP: f32 = 400.0;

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
    // New pass: drop last frame's menu items before this frame's buttons push.
    clear_menu_overlay_items();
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

/// A galley already submitted to a graphics layer this pass, in screen / global
/// logical points.
#[derive(Clone, Debug)]
struct PaintedText {
    text: String,
    rect: Rect,
}

/// Left-edge delta in logical points: `hit.min.x - text.min.x`.
/// Negative means the hit box starts to the left of the painted galley.
fn hit_minus_text_left(hit: Rect, text: Rect) -> f32 {
    hit.min.x - text.min.x
}

fn horizontal_gap(a: Rect, b: Rect) -> f32 {
    if a.max.x < b.min.x {
        b.min.x - a.max.x
    } else if b.max.x < a.min.x {
        a.min.x - b.max.x
    } else {
        0.0
    }
}

/// Pick the already-painted galley for this menu title that sits near `hit`.
/// Does not reconstruct a position from `hit` or `button_padding`.
fn find_painted_menu_text_rect(painted: &[PaintedText], title: &str, hit: Rect) -> Option<Rect> {
    let want = title.trim();
    if want.is_empty() || !hit.is_positive() {
        return None;
    }
    let mut best: Option<(f32, Rect)> = None;
    for item in painted {
        if item.text.trim() != want || !item.rect.is_positive() {
            continue;
        }
        if item.rect.max.y < hit.min.y - TEXT_MATCH_MAX_Y_SLACK
            || item.rect.min.y > hit.max.y + TEXT_MATCH_MAX_Y_SLACK
        {
            continue;
        }
        if horizontal_gap(item.rect, hit) > TEXT_MATCH_MAX_X_GAP {
            continue;
        }
        let dist = (item.rect.center() - hit.center()).length_sq();
        if best.map(|(d, _)| dist < d).unwrap_or(true) {
            best = Some((dist, item.rect));
        }
    }
    best.map(|(_, rect)| rect)
}

fn collect_text_shapes<'a>(shape: &'a Shape, out: &mut Vec<&'a egui::epaint::TextShape>) {
    match shape {
        Shape::Text(text) => out.push(text),
        Shape::Vec(children) => {
            for child in children {
                collect_text_shapes(child, out);
            }
        }
        _ => {}
    }
}

fn screen_rect_of_text_shape(
    text: &egui::epaint::TextShape,
    after_tessellation: egui::emath::TSTransform,
    to_global: Option<egui::emath::TSTransform>,
) -> Rect {
    let mut rect = if text.angle == 0.0 {
        text.galley.rect.translate(text.pos.to_vec2())
    } else {
        text.visual_bounding_rect()
    };
    if after_tessellation != egui::emath::TSTransform::IDENTITY {
        rect = after_tessellation.mul_rect(rect);
    }
    if let Some(to_global) = to_global {
        rect = to_global.mul_rect(rect);
    }
    rect
}

/// Read `Shape::Text` already submitted on `layer_id` this pass.
/// Does not layout or paint a new galley.
fn painted_texts_on_layer(ctx: &egui::Context, layer_id: egui::LayerId) -> Vec<PaintedText> {
    let to_global = ctx.layer_transform_to_global(layer_id);
    ctx.graphics(|layers| {
        let Some(list) = layers.get(layer_id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for clipped in list.all_entries() {
            let mut texts = Vec::new();
            collect_text_shapes(&clipped.shape, &mut texts);
            for text in texts {
                out.push(PaintedText {
                    text: text.galley.text().to_owned(),
                    rect: screen_rect_of_text_shape(
                        text,
                        clipped.transform_after_tessellation,
                        to_global,
                    ),
                });
            }
        }
        out
    })
}

#[cfg(test)]
fn find_painted_menu_text_rect_in_ui(ui: &Ui, title: &str, hit: Rect) -> Option<Rect> {
    let painted = painted_texts_on_layer(ui.ctx(), ui.layer_id());
    find_painted_menu_text_rect(&painted, title, hit)
}

fn menu_text_overlay_label(title: &str, hit: Rect, text_rect: Option<Rect>) -> String {
    match text_rect {
        Some(text_rect) => format!(
            "{title}  hit_left={:.1}  text_left={:.1}  hit-text={:+.1}",
            hit.min.x,
            text_rect.min.x,
            hit_minus_text_left(hit, text_rect)
        ),
        None => format!("{title}  hit_left={:.1}  text galley unavailable", hit.min.x),
    }
}

/// Anchor for the printed `hit-text` label, in client-area logical points.
///
/// Top-level menu hits often have `hit.min.y == 0`. Aligning `LEFT_BOTTOM` at
/// `hit.min` would draw the numbers above the client area, where the system
/// title bar clips them. Place the label with `LEFT_TOP` just below the hit
/// rect instead, and never at a negative y.
fn menu_text_overlay_label_anchor(hit: Rect) -> (Pos2, Align2) {
    let y = hit.max.y.max(0.0);
    (Pos2::new(hit.min.x, y), Align2::LEFT_TOP)
}

/// One top-level menu button's measurement for this pass.
/// Magenta/cyan boxes are always painted; the long label is chosen later.
struct MenuOverlayItem {
    hit: Rect,
    text: Option<Rect>,
    label: String,
}

thread_local! {
    static MENU_OVERLAY_ITEMS: std::cell::RefCell<Vec<MenuOverlayItem>> =
        std::cell::RefCell::new(Vec::new());
}

fn clear_menu_overlay_items() {
    MENU_OVERLAY_ITEMS.with(|c| c.borrow_mut().clear());
}

fn push_menu_overlay_item(item: MenuOverlayItem) {
    MENU_OVERLAY_ITEMS.with(|c| c.borrow_mut().push(item));
}

fn take_menu_overlay_items() -> Vec<MenuOverlayItem> {
    MENU_OVERLAY_ITEMS.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

/// At most one item. Prefer the galley under the pointer (the visible title
/// being hovered) so a shifted hit box from another item does not steal the
/// label; otherwise the hit box under the pointer. `None` when the pointer is
/// absent or not over any menu item — six long labels must not share one band.
fn pick_hovered_menu_overlay_item(
    items: &[MenuOverlayItem],
    pointer: Option<Pos2>,
) -> Option<usize> {
    let p = pointer?;
    if let Some(i) = items
        .iter()
        .position(|item| item.text.is_some_and(|text| text.contains(p)))
    {
        return Some(i);
    }
    items.iter().position(|item| item.hit.contains(p))
}

fn format_hud(ppp: f32, native_s: &str, max_s: &str, hovered_menu_label: Option<&str>) -> String {
    let mut s = format!(
        "{ENV_VAR}\n\
         ppp={ppp:.4}  native={native_s}  {max_s}\n\
         magenta=menu hit   cyan=painted menu galley   gold=hovered interact\n\
         values are logical points; cyan/hit-text unavailable if no galley\n\
         hover a top-level menu to print hit-text (also below that button)"
    );
    if let Some(label) = hovered_menu_label {
        s.push('\n');
        s.push_str(label);
    }
    s
}

/// Stroke each top-level in-window menu button's hit rect and the galley that
/// `menu_button` already painted. Does not allocate or change the button's
/// layout or hit area. `font_size` is unused; kept so call sites stay stable.
pub fn stroke_top_level_menu_button(
    ui: &Ui,
    response: &Response,
    text: &str,
    _font_size: f32,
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

    // Read the text shape already submitted on this button's layer. Never
    // reconstruct `text_pos` from `hit.min.x + button_padding.x`.
    let painted = painted_texts_on_layer(ui.ctx(), response.layer_id);
    let text_rect = find_painted_menu_text_rect(&painted, text, hit);

    let painter = ui.ctx().debug_painter();
    painter.rect_stroke(hit, 0.0, Stroke::new(1.5, COLOR_MENU_HIT), StrokeKind::Outside);
    if let Some(text_rect) = text_rect {
        painter.rect_stroke(
            text_rect,
            0.0,
            Stroke::new(1.5, COLOR_MENU_TEXT),
            StrokeKind::Outside,
        );
    }
    // Record the label; paint_hover_and_hud prints at most one (hovered).
    push_menu_overlay_item(MenuOverlayItem {
        hit,
        text: text_rect,
        label: menu_text_overlay_label(text, hit, text_rect),
    });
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

    let items = take_menu_overlay_items();
    let picked = pick_hovered_menu_overlay_item(&items, pointer);
    let hovered_menu_label = picked.map(|i| items[i].label.as_str());

    let screen = ctx.viewport_rect();
    if screen.is_positive() {
        painter.debug_text(
            Pos2::new(screen.max.x - 8.0, screen.min.y + 4.0),
            Align2::RIGHT_TOP,
            COLOR_HOVER_HIT,
            format_hud(ppp, &native_s, max_s, hovered_menu_label),
        );
    }

    if let Some(i) = picked {
        let (label_pos, label_align) = menu_text_overlay_label_anchor(items[i].hit);
        painter.debug_text(
            label_pos,
            label_align,
            COLOR_MENU_HIT,
            items[i].label.clone(),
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
    use super::{
        find_painted_menu_text_rect, find_painted_menu_text_rect_in_ui, format_hud,
        hit_minus_text_left, is_enabled_value, menu_text_overlay_label,
        menu_text_overlay_label_anchor, pick_hovered_menu_overlay_item, MenuOverlayItem,
        PaintedText,
    };
    use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect};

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

    fn rect_xywh(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(Pos2::new(x, y), egui::vec2(w, h))
    }

    #[test]
    fn hit_minus_text_left_reports_true_offset_not_padding() {
        // Windows #511-style: hit starts ~70 px left of the painted glyphs.
        let hit = rect_xywh(10.0, 8.0, 40.0, 20.0);
        let text = rect_xywh(80.0, 10.0, 28.0, 16.0);
        let delta = hit_minus_text_left(hit, text);
        assert!(
            (delta - (10.0 - 80.0)).abs() < f32::EPSILON,
            "delta={delta}"
        );
        // The previous padding reconstruction always produced ~-2.
        assert!(
            (delta + 2.0).abs() > 1.0,
            "must not collapse to -button_padding.x; delta={delta}"
        );
    }

    #[test]
    fn find_painted_menu_text_rect_uses_matching_nearby_galley() {
        let hit = rect_xywh(10.0, 8.0, 40.0, 20.0);
        let painted = [
            PaintedText {
                text: "帮助".into(),
                rect: rect_xywh(400.0, 10.0, 28.0, 16.0),
            },
            PaintedText {
                text: "视图".into(),
                rect: rect_xywh(80.0, 10.0, 28.0, 16.0),
            },
            // Same title, but on another row — must not win.
            PaintedText {
                text: "视图".into(),
                rect: rect_xywh(80.0, 200.0, 28.0, 16.0),
            },
        ];
        let found = find_painted_menu_text_rect(&painted, "视图", hit).expect("nearby title");
        assert!((found.min.x - 80.0).abs() < f32::EPSILON);
        let delta = hit_minus_text_left(hit, found);
        assert!((delta + 70.0).abs() < f32::EPSILON);
    }

    #[test]
    fn find_painted_menu_text_rect_is_none_when_galley_missing() {
        let hit = rect_xywh(10.0, 8.0, 40.0, 20.0);
        let painted = [PaintedText {
            text: "帮助".into(),
            rect: rect_xywh(80.0, 10.0, 28.0, 16.0),
        }];
        assert!(find_painted_menu_text_rect(&painted, "视图", hit).is_none());
        assert!(find_painted_menu_text_rect(&[], "视图", hit).is_none());
    }

    #[test]
    fn overlay_label_marks_missing_galley_and_does_not_print_hit_text() {
        let hit = rect_xywh(10.0, 8.0, 40.0, 20.0);
        let missing = menu_text_overlay_label("视图", hit, None);
        assert!(
            missing.contains("text galley unavailable"),
            "{missing}"
        );
        assert!(
            !missing.contains("hit-text"),
            "must not invent hit-text when the galley is missing: {missing}"
        );
        let present = menu_text_overlay_label("视图", hit, Some(rect_xywh(80.0, 10.0, 28.0, 16.0)));
        assert!(present.contains("text_left=80.0"), "{present}");
        assert!(present.contains("hit-text=-70.0"), "{present}");
    }

    #[test]
    fn menu_text_overlay_label_is_drawn_below_hit_not_clipped_by_title_bar() {
        // Top-level menu bar: hit.top is the top of the client area.
        let hit = rect_xywh(48.0, 0.0, 40.0, 32.0);
        let (pos, align) = menu_text_overlay_label_anchor(hit);
        assert_eq!(align, Align2::LEFT_TOP);
        assert!((pos.x - hit.min.x).abs() < f32::EPSILON);
        assert!((pos.y - hit.max.y).abs() < f32::EPSILON);
        assert!(
            pos.y >= 0.0,
            "label must stay in the client area, got y={}",
            pos.y
        );
        // The previous placement (LEFT_BOTTOM @ hit.min) drew at y<=0 and was
        // clipped by the system title bar, so printed hit-text was invisible.
        assert!(
            !(align == Align2::LEFT_BOTTOM && pos == hit.min),
            "must not place the label LEFT_BOTTOM at hit.min"
        );
        // A second item further right still anchors under its own hit box.
        let help = rect_xywh(400.0, 0.0, 40.0, 32.0);
        let (help_pos, _) = menu_text_overlay_label_anchor(help);
        assert!((help_pos.x - help.min.x).abs() < f32::EPSILON);
        assert!(help_pos.x > pos.x);
    }

    #[test]
    fn reads_already_painted_galley_left_not_hit_plus_padding() {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(rect_xywh(0.0, 0.0, 800.0, 600.0));
        let output = ctx.run_ui(input, |ui| {
            let title = "视图";
            let galley = ui.painter().layout_no_wrap(
                title.to_owned(),
                FontId::proportional(14.0),
                Color32::WHITE,
            );
            let painted_pos = Pos2::new(200.0, 20.0);
            // `galley()` is the same submission path `menu_button` uses.
            ui.painter()
                .galley(painted_pos, galley, Color32::WHITE);

            // Fake a hit box ~70 px to the left, as on Windows #511.
            // A padding reconstruction would report text_left ≈ 12 and
            // hit-text ≈ -2; the painted galley is at x=200.
            let hit = rect_xywh(10.0, 18.0, 40.0, 20.0);
            let found = find_painted_menu_text_rect_in_ui(ui, title, hit)
                .expect("must read the Shape::Text already submitted this pass");
            assert!(
                (found.min.x - 200.0).abs() < 1.0,
                "text_left must be the painted galley, got {}",
                found.min.x
            );
            let delta = hit_minus_text_left(hit, found);
            assert!(
                (delta - (10.0 - found.min.x)).abs() < 0.1,
                "delta={delta}"
            );
            assert!(
                delta.abs() > 50.0,
                "must not collapse to -button_padding.x; delta={delta}"
            );
        });
        output.drop_without_applying_deltas();
    }

    fn six_menu_items() -> Vec<MenuOverlayItem> {
        // Same horizontal menu band, Linux-like tight hit/text packing.
        ["Terminal", "Edit", "View", "Tools", "Team", "Help"]
            .into_iter()
            .enumerate()
            .map(|(i, title)| {
                let x = 10.0 + i as f32 * 50.0;
                let hit = rect_xywh(x, 0.0, 48.0, 32.0);
                let text = rect_xywh(x + 2.0, 8.0, 28.0, 16.0);
                MenuOverlayItem {
                    hit,
                    text: Some(text),
                    label: menu_text_overlay_label(title, hit, Some(text)),
                }
            })
            .collect()
    }

    #[test]
    fn only_the_hovered_menu_item_gets_a_long_label() {
        let items = six_menu_items();
        assert_eq!(items.len(), 6);
        assert!(
            pick_hovered_menu_overlay_item(&items, None).is_none(),
            "no pointer: do not print six labels on one band"
        );
        assert!(
            pick_hovered_menu_overlay_item(&items, Some(Pos2::new(400.0, 400.0))).is_none(),
            "pointer away from the menu bar: print no long labels"
        );

        let help_ptr = items[5].text.expect("help galley").center();
        let idx = pick_hovered_menu_overlay_item(&items, Some(help_ptr))
            .expect("Help under the pointer");
        assert_eq!(idx, 5, "only the hovered Help item");
        assert!(items[idx].label.contains("Help"), "{}", items[idx].label);
        assert!(items[idx].label.contains("hit-text"), "{}", items[idx].label);
        for (i, item) in items.iter().enumerate() {
            if i != idx {
                assert!(
                    !item.label.starts_with("Help"),
                    "other items must not be the Help label: {}",
                    item.label
                );
            }
        }
        let (pos, align) = menu_text_overlay_label_anchor(items[idx].hit);
        assert_eq!(align, Align2::LEFT_TOP);
        assert!((pos.x - items[idx].hit.min.x).abs() < f32::EPSILON);
        assert!((pos.y - items[idx].hit.max.y).abs() < f32::EPSILON);
        assert!(pos.y >= 0.0);
        assert!(
            !(align == Align2::LEFT_BOTTOM && pos == items[idx].hit.min),
            "must not place the label LEFT_BOTTOM at hit.min"
        );
    }

    #[test]
    fn hovered_label_prefers_visible_galley_over_another_items_hit() {
        // Windows #511-style: later item's hit can cover the earlier title.
        let a_hit = rect_xywh(10.0, 0.0, 40.0, 32.0);
        let a_text = rect_xywh(80.0, 8.0, 28.0, 16.0);
        let b_hit = rect_xywh(80.0, 0.0, 40.0, 32.0);
        let b_text = rect_xywh(150.0, 8.0, 28.0, 16.0);
        let items = vec![
            MenuOverlayItem {
                hit: a_hit,
                text: Some(a_text),
                label: menu_text_overlay_label("Terminal", a_hit, Some(a_text)),
            },
            MenuOverlayItem {
                hit: b_hit,
                text: Some(b_text),
                label: menu_text_overlay_label("Edit", b_hit, Some(b_text)),
            },
        ];
        let idx = pick_hovered_menu_overlay_item(&items, Some(a_text.center()))
            .expect("pointer on Terminal glyphs");
        assert_eq!(idx, 0);
        assert!(items[idx].label.contains("Terminal"), "{}", items[idx].label);
        assert!(!items[idx].label.contains("Edit"), "{}", items[idx].label);
    }

    #[test]
    fn hud_repeats_only_the_hovered_menu_label() {
        let help = "Help  hit_left=262.7  text_left=264.7  hit-text=-2.0";
        let hud = format_hud(1.0, "1.0000", "restored", Some(help));
        assert!(hud.contains("ppp=1.0000"), "{hud}");
        assert!(hud.contains(help), "{hud}");
        assert_eq!(
            hud.matches("hit-text=").count(),
            1,
            "HUD must repeat only the hovered item: {hud}"
        );
        let idle = format_hud(1.0, "1.0000", "restored", None);
        assert!(!idle.contains("hit-text="), "{idle}");
        assert!(!idle.contains("hit_left="), "{idle}");
        assert!(!idle.contains("Terminal"), "{idle}");
        assert!(!idle.contains("Help  "), "{idle}");
    }
}
