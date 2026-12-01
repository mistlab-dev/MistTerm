//! 左右分栏界面的统一间距（#536）。
//!
//! 命令片段库、设置、发送序列、自动化规则，以及同一套左右分栏的「文件」面板，
//! 共用这一组数字，避免有的贴边、有的 14px、有的 36px。
//!
//! - 分栏里的标题、列表/导航文字、字段名、输入框、卡片：距分栏线和该栏左右内缘 16px
//! - 输入框内文字：左右至少 12px，左对齐
//!
//! 弹窗若已有 [`Theme::spacing_modal_content_x`]（16px）外框内边，分栏行应先用
//! [`show_split_row_bleed`] 抵消水平内边，再在栏内使用本模块的 16px，避免叠成 32px。

use eframe::egui;

/// 分栏内容距分栏线和该栏左右内缘的水平内边。
pub const SPLIT_PANE_CONTENT_PAD_X: f32 = 16.0;

/// 这些分栏界面里，输入框内文字的最小水平内边。
pub const SPLIT_PANE_FIELD_TEXT_PAD_X: f32 = 12.0;

const FIELD_TEXT_PAD_TEMP_ID: &str = "mistterm_split_pane_field_text_pad";
const FIELD_TEXT_PAD_COUNT_ID: &str = "mistterm_split_pane_field_text_pad_count";

fn field_text_pad_id() -> egui::Id {
    egui::Id::new(FIELD_TEXT_PAD_TEMP_ID)
}

fn field_text_pad_count_id() -> egui::Id {
    egui::Id::new(FIELD_TEXT_PAD_COUNT_ID)
}

/// 栏内内容区的水平 inner margin（上下不加，以免改变原有纵向节奏）。
pub fn split_pane_content_margin() -> egui::Margin {
    egui::Margin::symmetric(SPLIT_PANE_CONTENT_PAD_X as i8, 0)
}

pub fn split_pane_content_frame() -> egui::Frame {
    egui::Frame::NONE.inner_margin(split_pane_content_margin())
}

/// 抵消弹窗内容区左右内边，让分栏底色铺到对话框左右内缘。
pub fn split_pane_bleed_outer_margin(modal_content_x: f32) -> egui::Margin {
    let x = modal_content_x as i8;
    egui::Margin {
        left: -x,
        right: -x,
        top: 0,
        bottom: 0,
    }
}

/// 在已有 `spacing_modal_content_x` 的弹窗里绘制分栏行：先向外扩展再由栏内 16px 收口。
pub fn show_split_row_bleed<R>(
    ui: &mut egui::Ui,
    modal_content_x: f32,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Frame::NONE
        .outer_margin(split_pane_bleed_outer_margin(modal_content_x))
        .show(ui, add_contents)
        .inner
}

/// 在一栏内给标题/列表/字段/输入框/卡片加上 16px 左右内边，并启用框内 12px 文字间距。
pub fn show_split_pane_content<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    split_pane_content_frame()
        .show(ui, |ui| {
            begin_split_pane_field_text_pad(ui);
            let out = add_contents(ui);
            end_split_pane_field_text_pad(ui);
            out
        })
        .inner
}

pub fn begin_split_pane_field_text_pad(ui: &egui::Ui) {
    ui.ctx().data_mut(|d| {
        let count_id = field_text_pad_count_id();
        let n = d.get_temp::<u32>(count_id).unwrap_or(0).saturating_add(1);
        d.insert_temp(count_id, n);
        d.insert_temp(field_text_pad_id(), SPLIT_PANE_FIELD_TEXT_PAD_X);
    });
}

pub fn end_split_pane_field_text_pad(ui: &egui::Ui) {
    ui.ctx().data_mut(|d| {
        let count_id = field_text_pad_count_id();
        let n = d.get_temp::<u32>(count_id).unwrap_or(0).saturating_sub(1);
        if n == 0 {
            let _ = d.remove_temp::<u32>(count_id);
            let _ = d.remove_temp::<f32>(field_text_pad_id());
        } else {
            d.insert_temp(count_id, n);
        }
    });
}

/// 在整个对话框/面板绘制期间启用框内 12px 文字间距（可与 [`show_split_pane_content`] 嵌套）。
pub fn with_split_pane_field_text_pad<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    begin_split_pane_field_text_pad(ui);
    let out = add_contents(ui);
    end_split_pane_field_text_pad(ui);
    out
}

pub fn split_pane_field_text_pad_active(ui: &egui::Ui) -> bool {
    ui.ctx()
        .data(|d| d.get_temp::<f32>(field_text_pad_id()))
        .is_some()
}

/// 表单输入的水平文字内边：分栏界面至少 12px，其它界面沿用原 token。
pub fn form_field_text_pad_x(ui: &egui::Ui, fallback: f32) -> f32 {
    ui.ctx()
        .data(|d| d.get_temp::<f32>(field_text_pad_id()))
        .unwrap_or(fallback)
        .max(if split_pane_field_text_pad_active(ui) {
            SPLIT_PANE_FIELD_TEXT_PAD_X
        } else {
            0.0
        })
}

/// 设置左栏：按最长标签 + 两侧 16px 计算宽度，避免标签贴到分栏线或被裁切。
pub fn split_pane_nav_width(max_label_w: f32, avail_w: f32, divider_w: f32) -> f32 {
    let needed = (max_label_w + SPLIT_PANE_CONTENT_PAD_X * 2.0 + 8.0).max(120.0);
    let half = avail_w * 0.5;
    let min_detail = 240.0;
    let room = (avail_w - divider_w - min_detail).max(0.0);
    // Prefer fitting the label + 16px*2; only cap when the dialog is extremely narrow.
    let upper = room.max(needed).min(half.max(needed));
    needed.min(upper)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_pane_tokens_are_the_locked_16_and_12() {
        assert_eq!(SPLIT_PANE_CONTENT_PAD_X, 16.0);
        assert_eq!(SPLIT_PANE_FIELD_TEXT_PAD_X, 12.0);
        let m = split_pane_content_margin();
        assert_eq!(m.left, 16);
        assert_eq!(m.right, 16);
        assert_eq!(m.top, 0);
        assert_eq!(m.bottom, 0);
    }

    #[test]
    fn bleed_cancels_modal_content_x_only_horizontally() {
        let bleed = split_pane_bleed_outer_margin(16.0);
        assert_eq!(bleed.left, -16);
        assert_eq!(bleed.right, -16);
        assert_eq!(bleed.top, 0);
        assert_eq!(bleed.bottom, 0);
    }

    #[test]
    fn nav_width_fits_label_plus_16px_each_side() {
        let label = 140.0;
        let w = split_pane_nav_width(label, 800.0, 1.0);
        assert!(
            w + 0.01 >= label + SPLIT_PANE_CONTENT_PAD_X * 2.0,
            "nav width {w} must fit label {label} plus 16px on both sides"
        );
        assert!(
            w <= 400.0,
            "nav should leave room for the detail pane, got {w}"
        );
    }

    #[test]
    fn nav_width_does_not_clip_long_label_on_typical_prefs_dialog() {
        // 「Extension modules」一类长标签约 130–160px，旧栏宽上限 120 会裁字。
        let w = split_pane_nav_width(160.0, 720.0, 1.0);
        assert!(w >= 160.0 + 32.0);
        assert!(w < 720.0 * 0.5);
    }

    #[test]
    fn field_text_pad_is_at_least_12_only_inside_split_pane_scope() {
        egui::__run_test_ui(|ui| {
            assert!(!split_pane_field_text_pad_active(ui));
            assert_eq!(form_field_text_pad_x(ui, 6.0), 6.0);
            begin_split_pane_field_text_pad(ui);
            assert!(split_pane_field_text_pad_active(ui));
            assert_eq!(form_field_text_pad_x(ui, 6.0), 12.0);
            end_split_pane_field_text_pad(ui);
            assert!(!split_pane_field_text_pad_active(ui));
            assert_eq!(form_field_text_pad_x(ui, 6.0), 6.0);
        });
    }

    #[test]
    fn show_split_pane_content_and_dialog_scope_enable_12px_for_inputs_and_combos() {
        egui::__run_test_ui(|ui| {
            assert_eq!(form_field_text_pad_x(ui, 6.0), 6.0);
            with_split_pane_field_text_pad(ui, |ui| {
                assert_eq!(form_field_text_pad_x(ui, 6.0), 12.0);
                show_split_pane_content(ui, |ui| {
                    assert_eq!(form_field_text_pad_x(ui, 6.0), 12.0);
                });
                // inner show_split_pane_content must not clear the dialog-level flag
                assert_eq!(form_field_text_pad_x(ui, 6.0), 12.0);
            });
            assert_eq!(form_field_text_pad_x(ui, 6.0), 6.0);
        });
    }
}
