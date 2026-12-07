use super::*;

/// 顶栏菜单弹出层(§2：圆角、内边距、悬停色)
pub fn apply_menu_popup_style(ui: &mut Ui, theme: &Theme) {
    apply_popup_widget_visuals(&mut ui.style_mut().visuals, theme);
    ui.style_mut().spacing.button_padding = egui::vec2(10.0, 5.0);
    ui.style_mut().spacing.item_spacing = egui::vec2(4.0, 2.0);
}

/// 菜单行宽：
/// - sizing pass(隐藏测量帧)用真实内容宽，避免初始大可用宽度把弹窗撑大；
/// - 正式帧铺满可用宽度，保证 hover 背景完整覆盖整行。
fn menu_row_width(ui: &Ui, content_w: f32) -> f32 {
    if ui.is_sizing_pass() {
        content_w
    } else {
        ui.available_width().max(content_w)
    }
}

/// 菜单分组小标题（不可点；与分隔线搭配用）。
pub fn popup_menu_section_label(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.add_space(4.0);
    ui.label(
        RichText::new(text)
            .size(theme.font_size_caption())
            .color(theme.text_tertiary()),
    );
    ui.add_space(2.0);
}

/// 右键菜单 / 终端 Tab 菜单等(与顶栏菜单同色)
#[inline]
pub fn apply_context_menu_style(ui: &mut Ui, theme: &Theme) {
    apply_menu_popup_style(ui, theme);
}

/// 主题子菜单左侧勾选列(固定宽，与 [`menu_theme_item`] 成对使用)。
pub fn menu_theme_check_slot(ui: &mut Ui, theme: &Theme, selected: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
    if selected {
        icons::paint_icon(
            ui,
            rect,
            IconId::Check,
            theme.accent_color(),
            theme.font_size_menu_item(),
        );
    }
}

/// 视图菜单等开关项(无左侧 18px 勾选列，避免未选中时文字前大块空白)
pub fn menu_toggle_item(ui: &mut Ui, theme: &Theme, selected: bool, name: &str) -> egui::Response {
    menu_selectable_row(ui, theme, selected, name, false)
}

/// 主题子菜单一行：勾选列 + 可选标签(选中项文字用 accent)。
pub fn menu_theme_item(ui: &mut Ui, theme: &Theme, selected: bool, name: &str) -> egui::Response {
    menu_selectable_row(ui, theme, selected, name, true)
}


/// 设置页左栏导航行（#536）：不要菜单那套「12px 按钮内边 + 勾选槽」，
/// 否则文字会距栏左缘约 36px。文字由调用方的 16px 栏内边承托。
/// #562：文字本身再缩进 12px，不再顶着高亮块左缘（与分栏输入框内文字 12px 对齐）。
pub fn preferences_nav_item(
    ui: &mut Ui,
    theme: &Theme,
    selected: bool,
    name: &str,
) -> egui::Response {
    let prev = ui.spacing().button_padding;
    ui.spacing_mut().button_padding = egui::vec2(0.0, prev.y);
    let response = menu_selectable_row_inset(ui, theme, selected, name, false, NAV_TEXT_INSET_X);
    ui.spacing_mut().button_padding = prev;
    response
}

/// 设置左栏导航行文字相对行首（高亮块左缘）的水平缩进。
pub const NAV_TEXT_INSET_X: f32 = 12.0;

/// 菜单/偏好里的可选行：弱灰悬停/选中底 + 可选左侧 ✓，不再用文本拖选高亮。
fn menu_selectable_row(
    ui: &mut Ui,
    theme: &Theme,
    selected: bool,
    name: &str,
    with_check: bool,
) -> egui::Response {
    menu_selectable_row_inset(ui, theme, selected, name, with_check, 0.0)
}

fn menu_selectable_row_inset(
    ui: &mut Ui,
    theme: &Theme,
    selected: bool,
    name: &str,
    with_check: bool,
    text_inset_x: f32,
) -> egui::Response {
    let px = theme.font_size_menu_item();
    let pad = ui.spacing().button_padding;
    let check_w = if with_check { 18.0 } else { 0.0 };
    let check_gap = if with_check { 6.0 } else { 0.0 };
    let text_color = if selected {
        theme.accent_color()
    } else {
        theme.text_primary()
    };
    let galley = ui.ctx().fonts_mut(|f| {
        f.layout_no_wrap(
            name.to_owned(),
            egui::FontId::proportional(px),
            text_color,
        )
    });
    let content_w = text_inset_x + pad.x * 2.0 + check_w + check_gap + galley.size().x;
    let row_w = menu_row_width(ui, content_w);
    let row_h = (galley.size().y + pad.y * 2.0).max(ui.spacing().interact_size.y);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(row_w, row_h), Sense::click());
    let rounding = theme.radius_list_item();
    if selected {
        ui.painter()
            .rect_filled(rect, rounding, theme.color_list_row_selected_fill());
    } else if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, rounding, theme.list_row_hover_bg());
    }
    let mut x = rect.min.x + pad.x + text_inset_x;
    if with_check {
        let check_rect = egui::Rect::from_min_size(
            egui::pos2(x, rect.center().y - 9.0),
            egui::vec2(18.0, 18.0),
        );
        if selected {
            icons::paint_icon(
                ui,
                check_rect,
                IconId::Check,
                theme.accent_color(),
                px,
            );
        }
        x += check_w + check_gap;
    }
    let text_pos = egui::pos2(x, rect.center().y - galley.size().y * 0.5);
    ui.painter().galley(text_pos, galley, egui::Color32::WHITE);
    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    // #311：自定义 Sense::click 行不会触发 egui Button 的关菜单路径；点选后主动关闭。
    if response.clicked() && egui::menu::is_in_menu(ui) {
        ui.close();
    }
    response
}

/// 顶栏 / 菜单项文字(可选快捷键后缀；仅用于无布局需求的简单标签)
pub fn menu_item_label(theme: &Theme, title: &str, shortcut: Option<&str>) -> RichText {
    let text = if let Some(sc) = shortcut {
        format!("{}  {}", title, sc)
    } else {
        title.to_string()
    };
    RichText::new(text)
        .size(theme.font_size_menu_item())
        .color(theme.text_secondary())
}

fn layout_menu_line(ui: &Ui, text: &str, px: f32, color: Color32) -> std::sync::Arc<egui::Galley> {
    let font_id = egui::FontId::proportional(px);
    ui.fonts_mut(|fonts| fonts.layout_no_wrap(text.to_owned(), font_id, color))
}

/// 测量下拉菜单行内容宽(标题 + 可选快捷键)
pub fn measure_popup_menu_row_width(
    ui: &Ui,
    theme: &Theme,
    title: &str,
    shortcut: Option<&str>,
) -> f32 {
    let px = theme.font_size_menu_item();
    let pad = ui.spacing().button_padding;
    let title_w = layout_menu_line(ui, title, px, Color32::WHITE).size().x;
    let shortcut_w = shortcut
        .map(|s| layout_menu_line(ui, s, px, Color32::WHITE).size().x)
        .unwrap_or(0.0);
    let gap = if shortcut.is_some() {
        theme.spacing_menu_shortcut_gap()
    } else {
        0.0
    };
    pad.x * 2.0 + title_w + gap + shortcut_w
}

/// 统一菜单弹出层宽度，避免无快捷键项悬停背景只铺半行
pub fn prime_menu_popup_width(ui: &mut Ui, min_content_width: f32) {
    if min_content_width.is_finite() && min_content_width > 0.0 {
        ui.set_min_width(min_content_width);
    }
}

/// 下拉菜单行：标题居左、快捷键居右(整行可点)
pub fn popup_menu_button_shortcut_enabled(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    shortcut: Option<&str>,
    enabled: bool,
) -> Response {
    let px = theme.font_size_menu_item();
    let pad = ui.spacing().button_padding;
    let title_color = if enabled {
        theme.text_primary()
    } else {
        theme.text_tertiary()
    };
    let title_g = layout_menu_line(ui, title, px, title_color);
    let shortcut_w = shortcut
        .map(|s| layout_menu_line(ui, s, px, theme.text_tertiary()).size().x)
        .unwrap_or(0.0);
    let gap = if shortcut.is_some() {
        theme.spacing_menu_shortcut_gap()
    } else {
        0.0
    };
    let content_w = pad.x * 2.0 + title_g.size().x + gap + shortcut_w;
    let row_w = menu_row_width(ui, content_w);
    let content_h = title_g.size().y;
    let row_h = (content_h + pad.y * 2.0).max(ui.spacing().interact_size.y);

    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(row_w, row_h), sense);

    if ui.is_enabled() {
        let rounding = theme.radius_list_item();
        if enabled && (response.hovered() || response.has_focus()) {
            ui.painter()
                .rect_filled(rect, rounding, theme.list_row_hover_bg());
        }
        let title_pos = egui::pos2(rect.min.x + pad.x, rect.center().y - title_g.size().y * 0.5);
        ui.painter().galley(title_pos, title_g, egui::Color32::WHITE);
        if let Some(sc) = shortcut {
            let sc_color = if enabled {
                theme.text_tertiary()
            } else {
                theme.color_form_hint()
            };
            let sg = layout_menu_line(ui, sc, px, sc_color);
            let shortcut_pos = egui::pos2(
                rect.max.x - pad.x - sg.size().x,
                rect.center().y - sg.size().y * 0.5,
            );
            ui.painter().galley(shortcut_pos, sg, egui::Color32::WHITE);
        }
    }

    if response.hovered() && enabled && ui.is_enabled() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    // #311：点菜单项后关闭弹出层，否则面板切换被菜单挡住像「无反应」。
    if response.clicked() && enabled && egui::menu::is_in_menu(ui) {
        ui.close();
    }

    response
}

/// 下拉菜单行(默认可点)
pub fn popup_menu_button_shortcut(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    shortcut: Option<&str>,
) -> Response {
    popup_menu_button_shortcut_enabled(ui, theme, title, shortcut, true)
}

/// 菜单项 + 当前平台主修饰键快捷键(`⌘ + n` / `Ctrl + n`)。
pub fn popup_menu_button_accel(ui: &mut Ui, theme: &Theme, title: &str, key: &str) -> Response {
    let shortcut = crate::platform::accel(key);
    popup_menu_button_shortcut(ui, theme, title, Some(&shortcut))
}

/// 菜单项 + `⌘ + Shift + j` / `Ctrl + Shift + j`。
pub fn popup_menu_button_accel_shift(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    key: &str,
) -> Response {
    let shortcut = crate::platform::accel_shift(key);
    popup_menu_button_shortcut(ui, theme, title, Some(&shortcut))
}

/// 菜单项 + 当前平台主修饰键快捷键(`⌘ + n` / `Ctrl + n`)— 仅文案，供旧调用。
pub fn menu_item_label_accel(theme: &Theme, title: &str, key: &str) -> RichText {
    let shortcut = crate::platform::accel(key);
    menu_item_label(theme, title, Some(&shortcut))
}

/// 菜单项 + `⌘ + Shift + j` / `Ctrl + Shift + j` — 仅文案，供旧调用。
pub fn menu_item_label_accel_shift(theme: &Theme, title: &str, key: &str) -> RichText {
    let shortcut = crate::platform::accel_shift(key);
    menu_item_label(theme, title, Some(&shortcut))
}

/// 弹出菜单 / 右键 / Tab 菜单项(与顶栏菜单同字号，非面板灰钮)
pub fn popup_menu_button(ui: &mut Ui, theme: &Theme, label: &str) -> Response {
    popup_menu_button_shortcut(ui, theme, label, None)
}

/// 带启用态的弹出菜单项
pub fn popup_menu_button_enabled(
    ui: &mut Ui,
    theme: &Theme,
    label: &str,
    enabled: bool,
) -> Response {
    popup_menu_button_shortcut_enabled(ui, theme, label, None, enabled)
}
