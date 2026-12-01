//! 主题系统
//!
//! 提供多主题切换和自定义功能，包括暗夜、晨曦、海洋、森林四种内置主题。

use eframe::egui::{self, Color32};
use serde::{Deserialize, Serialize};

#[path = "theme_manager.rs"]
mod theme_manager;
#[path = "theme_presets.rs"]
mod theme_presets;
#[path = "theme_sftp.rs"]
mod theme_sftp;

pub use theme_manager::{is_deprecated_dark_theme_storage_name, ThemeManager};
pub use theme_sftp::SftpFileTone;

/// 主题颜色配置
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Theme {
    /// 主题名称(用于显示和配置保存)
    pub name: String,
    /// 窗口外背景色
    pub bg_body: Color32Serializable,
    /// 面板底色(侧边栏等)
    pub bg_window: Color32Serializable,
    /// 终端区域/激活 Tab 背景色
    pub bg_terminal: Color32Serializable,
    /// Tab 栏背景色
    pub bg_tab_bar: Color32Serializable,
    /// 悬停背景色
    pub bg_hover: Color32Serializable,
    /// 选中背景色
    pub bg_selected: Color32Serializable,
    /// 高亮文字颜色
    pub fg_high: Color32Serializable,
    /// 普通文字颜色
    pub fg_medium: Color32Serializable,
    /// 暗淡文字颜色
    pub fg_low: Color32Serializable,
    /// 主色调(按钮、状态栏等)
    pub accent: Color32Serializable,
    /// 主色调暗(悬停状态等)
    pub accent_dim: Color32Serializable,
    /// 边框颜色
    pub border: Color32Serializable,
    /// 边框分隔线色
    pub border_divider: Color32Serializable,
    /// 成功色(在线状态等)
    pub green: Color32Serializable,
    /// 绿色暗色(在线状态 dim)
    pub green_dim: Color32Serializable,
    /// 错误色(离线状态等)
    pub red: Color32Serializable,
    /// 警告/琥珀色(中等负载、中间档位进度等)
    #[serde(default = "default_theme_amber")]
    pub amber: Color32Serializable,
}

fn default_theme_amber() -> Color32Serializable {
    Color32Serializable::new(255, 200, 50)
}

/// 用于 serde 序列化的 Color32 包装
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Color32Serializable {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color32Serializable {
    pub fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub fn with_alpha(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn to_color32(&self) -> Color32 {
        Color32::from_rgba_unmultiplied(self.r, self.g, self.b, self.a)
    }

    pub fn from_color32(color: Color32) -> Self {
        let [r, g, b, a] = color.to_array();
        Self { r, g, b, a }
    }
}

impl Theme {
    /// 转换为 egui::Color32
    pub fn bg_body_color(&self) -> Color32 {
        self.bg_body.to_color32()
    }

    pub fn bg_window_color(&self) -> Color32 {
        self.bg_window.to_color32()
    }

    pub fn bg_terminal_color(&self) -> Color32 {
        self.bg_terminal.to_color32()
    }

    pub fn bg_tab_bar_color(&self) -> Color32 {
        self.bg_tab_bar.to_color32()
    }

    /// 顶栏 / 底栏 / 左边图标栏底色，必须不透明。
    /// 菜单与标签栏共用此色，不拆成两套；相对终端底略提亮（浅色则略压暗），一眼可分。
    /// 不改 [`bg_terminal`] / [`surface_terminal`]。
    pub fn chrome_bar_fill(&self) -> Color32 {
        Self::lift_surface_from(
            self.bg_tab_bar_color(),
            self.bg_terminal_color(),
            Self::CHROME_TERMINAL_MIN_CONTRAST,
            Self::SURFACE_LIFT_MAX_DELTA,
        )
    }

    /// 底栏等：保留少量垂直 margin，避免徽章/字被裁切。
    pub fn frame_chrome_bar(&self) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.chrome_bar_fill())
            .inner_margin(self.margin_chrome_bar())
    }

    /// 顶栏菜单行：垂直 margin 必须为 0。
    /// `TopBottomPanel::exact_size(H)` + `set_min_height(H)` 时若再加上下 padding，
    /// egui Frame 会把面板撑到 H+pad，菜单与 Tab 之间会出现「多出来的空行」。
    pub fn frame_top_chrome(&self) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.chrome_bar_fill())
            .inner_margin(egui::Margin::symmetric((self.spacing_status_bar_x()) as i8, (0.0) as i8))
    }

    /// 中央工作区 Panel：须不透明，勿用 TRANSPARENT(浅色主题会露出窗口黑底)
    pub fn frame_central_workspace(&self) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.bg_body_color())
            .inner_margin(egui::Margin::ZERO)
            .outer_margin(egui::Margin::ZERO)
    }

    pub fn bg_hover_color(&self) -> Color32 {
        self.bg_hover.to_color32()
    }

    pub fn bg_selected_color(&self) -> Color32 {
        self.bg_selected.to_color32()
    }

    /// 高亮前景。暗夜主题的 `fg_high` 存的是 alpha 档位，须用 [`fg_high_alpha`] 解析为可读实色。
    pub fn fg_high_color(&self) -> Color32 {
        if self.is_light_theme() || self.uses_solid_fg_palette() {
            self.fg_high.to_color32()
        } else {
            self.fg_high_alpha(self.fg_high.a)
        }
    }

    pub fn fg_medium_color(&self) -> Color32 {
        if self.is_light_theme() || self.uses_solid_fg_palette() {
            self.fg_medium.to_color32()
        } else {
            self.fg_high_alpha(self.fg_medium.a)
        }
    }

    pub fn fg_low_color(&self) -> Color32 {
        if self.is_light_theme() || self.uses_solid_fg_palette() {
            self.fg_low.to_color32()
        } else {
            self.fg_high_alpha(self.fg_low.a)
        }
    }

    /// 浅色主题(晨曦等)：语义色须用实色档位，勿用 `fg_high_alpha`(在浅底上几乎不可见)。
    pub fn is_light_theme(&self) -> bool {
        self.bg_body.r >= 128
    }

    /// 前景为实色档位(暗夜、晨曦、海洋、森林)；自定义主题若 `fg_high.a < 250` 则走 [`fg_high_alpha`]。
    pub fn uses_solid_fg_palette(&self) -> bool {
        self.fg_high.a >= 250
    }

    /// 暗夜默认中性灰控件样式(实色底、无硬边框等)。
    /// 与 OS 无关：Win / macOS / Linux 在 egui 下共用同一套绘制逻辑。
    pub fn uses_modern_palette(&self) -> bool {
        self.name == "暗夜"
    }

    /// 1 物理像素线宽(HiDPI / 125% / 150% 缩放时不糊边)。
    #[inline]
    pub fn hairline_width(&self, ctx: &egui::Context) -> f32 {
        1.0 / ctx.pixels_per_point()
    }

    /// Tab 底栏指示线高度(2 物理像素)。
    #[inline]
    pub fn tab_indicator_height(&self, ctx: &egui::Context) -> f32 {
        2.0 / ctx.pixels_per_point()
    }

    /// 将 Y 坐标对齐到物理像素网格(Windows 非整数缩放尤其需要)。
    #[inline]
    pub fn snap_y_to_pixel(&self, ctx: &egui::Context, y: f32) -> f32 {
        let ppp = ctx.pixels_per_point();
        (y * ppp).round() / ppp
    }

    /// 将 X 坐标对齐到物理像素网格。
    #[inline]
    pub fn snap_x_to_pixel(&self, ctx: &egui::Context, x: f32) -> f32 {
        let ppp = ctx.pixels_per_point();
        (x * ppp).round() / ppp
    }

    /// 矩形对齐物理像素，减少圆角/填充在 fractional DPI 下的渗色。
    #[inline]
    pub fn snap_rect_to_pixels(&self, ctx: &egui::Context, rect: egui::Rect) -> egui::Rect {
        let ppp = ctx.pixels_per_point();
        let snap = |v: f32| (v * ppp).round() / ppp;
        egui::Rect::from_min_max(
            egui::pos2(snap(rect.min.x), snap(rect.min.y)),
            egui::pos2(snap(rect.max.x), snap(rect.max.y)),
        )
    }

    /// 次要正文(标签、侧栏图标、Tab ×/+ 等)— 与 [`fg_medium_color`] 同一档位
    #[inline]
    fn muted_secondary_text(&self) -> Color32 {
        self.fg_medium_color()
    }

    /// 更弱文字(占位 hint、离线状态等)— 与 [`fg_low_color`] 同一档位
    #[inline]
    fn muted_tertiary_text(&self) -> Color32 {
        self.fg_low_color()
    }

    pub fn accent_color(&self) -> Color32 {
        self.accent.to_color32()
    }

    pub fn accent_dim_color(&self) -> Color32 {
        self.accent_dim.to_color32()
    }

    pub fn border_color(&self) -> Color32 {
        self.border.to_color32()
    }

    pub fn border_divider_color(&self) -> Color32 {
        self.border_divider.to_color32()
    }

    // ── Theme Token v2：表面 / 描边 / 文字(业务优先调这些方法，勿用 fg_high_alpha 画边框)──

    /// 窗口外背景(= `bg_body`)
    #[inline]
    pub fn surface_body(&self) -> Color32 {
        self.bg_body_color()
    }

    /// 侧栏 / 右 dock / 弹窗面板底(= `bg_window`)
    #[inline]
    pub fn surface_panel(&self) -> Color32 {
        self.bg_window_color()
    }

    /// 标题条等抬升表面(= `bg_tab_bar`)。顶栏 / 标签栏 / 左边图标栏请用 [`chrome_bar_fill`]，
    /// 那一档会相对终端底略提亮，并保持菜单与标签栏同色。
    #[inline]
    pub fn surface_elevated(&self) -> Color32 {
        self.bg_tab_bar_color()
    }

    /// 菜单 / 下拉弹出层底色：暗夜比面板再亮一档，与主界面区分。
    #[inline]
    pub fn color_menu_popup_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgb(0x2d, 0x2d, 0x30)
        } else {
            self.color_panel_surface()
        }
    }

    /// 终端区 / 激活 Tab(= `bg_terminal`)。#533 不改此色，也不改左右分屏里两个终端的背景。
    #[inline]
    pub fn surface_terminal(&self) -> Color32 {
        self.bg_terminal_color()
    }

    /// 左右分栏的左栏（分类 / 列表）底色。相对面板正文略提亮（浅色则略压暗），空白处也能分清。
    #[inline]
    pub fn color_split_nav_fill(&self) -> Color32 {
        Self::lift_surface_from(
            self.surface_panel(),
            self.color_split_detail_fill(),
            Self::SPLIT_PANE_MIN_CONTRAST,
            Self::SURFACE_LIFT_MAX_DELTA,
        )
    }

    /// 左右分栏的右栏（内容 / 编辑区）底色，沿用面板正文，不改右 dock / 连接列表表面。
    #[inline]
    pub fn color_split_detail_fill(&self) -> Color32 {
        self.surface_panel()
    }

    /// 左右分栏中缝。1 逻辑像素，颜色强于默认 `separator`，不另留空条。
    #[inline]
    pub fn color_split_pane_divider(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 40)
        } else if self.uses_modern_palette() {
            self.fg_high_alpha(40)
        } else if self.uses_solid_fg_palette() {
            self.border_divider_color()
        } else {
            self.fg_high_alpha(36)
        }
    }

    /// 左右分栏中缝宽度（逻辑 px）。
    #[inline]
    pub fn size_split_pane_divider_w(&self) -> f32 {
        1.0
    }

    /// 正文 / 主标签
    #[inline]
    pub fn text_primary(&self) -> Color32 {
        self.fg_high_color()
    }

    /// 次要正文(节标题、图标、Tab 控件)
    #[inline]
    pub fn text_secondary(&self) -> Color32 {
        self.muted_secondary_text()
    }

    /// 占位 / hint / 离线状态
    #[inline]
    pub fn text_tertiary(&self) -> Color32 {
        self.muted_tertiary_text()
    }

    /// 面板外框线宽(逻辑 px)
    pub fn stroke_width_panel(&self) -> f32 {
        if self.uses_modern_palette() {
            0.0
        } else {
            1.0
        }
    }

    #[inline]
    pub fn panel_stroke_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.fg_high_alpha(8)
        } else if self.uses_solid_fg_palette() {
            self.border_divider_color()
        } else {
            self.border_color()
        }
    }

    #[inline]
    pub fn divider_stroke_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.fg_high_alpha(10)
        } else if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 22)
        } else {
            self.border_divider_color()
        }
    }

    /// 右 dock 标题行下分隔线(比 accent 满色更淡，避免「格子感」)
    #[inline]
    pub fn color_dock_header_divider(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.fg_high_alpha(12)
        } else {
            self.accent_alpha(48)
        }
    }

    /// AI 用户消息气泡底(弱填充，避免短句看起来像可点按钮)
    #[inline]
    pub fn color_ai_user_bubble_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.accent_alpha(36)
        } else {
            self.accent_alpha(14)
        }
    }

    /// AI 用户消息气泡描边(modern 下轻描边，弱于控件按钮)
    #[inline]
    pub fn color_ai_user_bubble_stroke(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.accent_alpha(55)
        } else {
            Color32::TRANSPARENT
        }
    }

    /// Markdown 围栏代码块底
    #[inline]
    pub fn color_markdown_code_block_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 16)
        } else {
            self.color_text_input_fill()
        }
    }

    /// Markdown 围栏代码块语言标签(bash 等)
    #[inline]
    pub fn color_markdown_code_lang_label(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.text_primary()
        } else {
            self.color_form_hint()
        }
    }

    /// Markdown 行内 `code` 高亮底
    #[inline]
    pub fn color_markdown_inline_code_bg(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 10)
        } else if self.uses_modern_palette() {
            self.fg_high_alpha(7)
        } else {
            self.fg_high_alpha(10)
        }
    }

    /// SFTP / 文件列表行悬停(略强于全局 list hover，便于点选)
    #[inline]
    pub fn color_file_list_row_hover_bg(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.fg_high_alpha(16)
        } else {
            self.list_row_hover_bg()
        }
    }

    /// 输入框 / 搜索框描边色
    #[inline]
    pub fn stroke_input_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.divider_stroke_color()
        } else {
            self.border_color()
        }
    }

    /// 聚焦环描边色
    #[inline]
    pub fn stroke_focus_color(&self) -> Color32 {
        self.accent_alpha(51)
    }

    pub fn panel_stroke(&self) -> egui::Stroke {
        egui::Stroke::new(self.stroke_width_panel(), self.panel_stroke_color())
    }

    pub fn divider_stroke(&self) -> egui::Stroke {
        egui::Stroke::new(self.stroke_width_panel(), self.divider_stroke_color())
    }

    pub fn stroke_input(&self) -> egui::Stroke {
        egui::Stroke::new(self.stroke_width_panel(), self.stroke_input_color())
    }

    pub fn green_color(&self) -> Color32 {
        self.green.to_color32()
    }

    pub fn green_dim_color(&self) -> Color32 {
        self.green_dim.to_color32()
    }

    pub fn red_color(&self) -> Color32 {
        self.red.to_color32()
    }

    pub fn amber_color(&self) -> Color32 {
        self.amber.to_color32()
    }

    /// 监控指标常态基色：CPU(暗夜蓝，其它主题绿)
    #[inline]
    pub fn metric_cpu_base_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgb(0x4a, 0x9e, 0xff) // #4a9eff
        } else {
            self.green_color()
        }
    }

    /// 监控指标常态基色：内存(暗夜紫，其它主题 accent)
    #[inline]
    pub fn metric_mem_base_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgb(0xb4, 0x8e, 0xad) // #b48ead
        } else {
            self.accent_color()
        }
    }

    /// 监控指标常态基色：磁盘(暗夜青绿，其它主题 accent)
    #[inline]
    pub fn metric_disk_base_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgb(0x4e, 0xc9, 0xb0) // #4ec9b0
        } else {
            self.accent_color()
        }
    }

    /// 监控告警黄(暗夜 #dcb67a，其它主题 amber)
    #[inline]
    pub fn metric_warn_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgb(0xdc, 0xb6, 0x7a) // #dcb67a
        } else {
            self.amber_color()
        }
    }

    /// 监控告警红(暗夜 #e05c5c，其它主题 red)
    #[inline]
    pub fn metric_alert_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgb(0xe0, 0x5c, 0x5c) // #e05c5c
        } else {
            self.red_color()
        }
    }

    /// 监控进度条轨道底(暗夜用 inset，彩色主题用 border)
    #[inline]
    pub fn metric_bar_track_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.color_subtle_inset_fill()
        } else {
            self.border_color()
        }
    }

    /// 进度条填充。实色，和文本拖选底 [`color_text_selection_bg`] 分开。
    ///
    /// egui 裸 `ProgressBar` 在未调用 `.fill()` 时复用 `selection.bg_fill`。
    /// 暗夜里那是半透明白，百分比又是白字，叠在一起读不清。这里给四套预设各一档
    /// 饱和填充，白字对比至少 4.5:1。
    #[inline]
    pub fn color_progress_fill(&self) -> Color32 {
        if self.is_light_theme() {
            self.accent_color()
        } else if self.name == "海洋" {
            // accent (70,130,180) 上白字只有约 4.1:1，压深一档。
            Color32::from_rgb(62, 120, 170)
        } else if self.name == "森林" {
            // accent (90,170,100) 上白字约 2.9:1，用更深的绿。
            Color32::from_rgb(52, 128, 70)
        } else {
            // 暗夜 accent_dim #0078D4。亮青 accent 上白字不够。
            self.accent_dim_color()
        }
    }

    /// 进度条轨道（未填充部分）。不透明，叠在面板上仍能看出槽。
    #[inline]
    pub fn color_progress_track(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgb(168, 172, 180)
        } else if self.name == "海洋" {
            Color32::from_rgb(48, 70, 92)
        } else if self.name == "森林" {
            Color32::from_rgb(52, 78, 62)
        } else {
            Color32::from_rgb(74, 74, 74)
        }
    }

    /// 进度条条内标签（百分比、传输说明）。按填充色取对比，四套预设都是白字。
    #[inline]
    pub fn color_progress_label(&self) -> Color32 {
        let _ = self;
        Color32::WHITE
    }

    /// CPU 使用率进度条 / 图例色(暗夜基色 + 70/90 阶梯，其它主题沿用旧阶梯)
    pub fn metric_cpu_bar_color(&self, pct: f32) -> Color32 {
        if self.uses_modern_palette() {
            if pct >= 90.0 {
                self.metric_alert_color()
            } else if pct >= 70.0 {
                self.metric_warn_color()
            } else {
                self.metric_cpu_base_color()
            }
        } else if pct < 50.0 {
            self.green_color()
        } else if pct < 80.0 {
            self.amber_color()
        } else {
            self.red_color()
        }
    }

    /// 内存使用率进度条 / 图例色(暗夜基色 + 85/95 阶梯，其它主题沿用旧阶梯)
    pub fn metric_mem_bar_color(&self, pct: f32) -> Color32 {
        if self.uses_modern_palette() {
            if pct >= 95.0 {
                self.metric_alert_color()
            } else if pct >= 85.0 {
                self.metric_warn_color()
            } else {
                self.metric_mem_base_color()
            }
        } else if pct < 70.0 {
            self.accent_color()
        } else if pct < 90.0 {
            self.amber_color()
        } else {
            self.red_color()
        }
    }

    /// 磁盘使用率进度条 / 图例色(暗夜基色 + 85/95 阶梯，其它主题沿用旧阶梯)
    pub fn metric_disk_bar_color(&self, pct: f32) -> Color32 {
        if self.uses_modern_palette() {
            if pct >= 95.0 {
                self.metric_alert_color()
            } else if pct >= 85.0 {
                self.metric_warn_color()
            } else {
                self.metric_disk_base_color()
            }
        } else if pct < 70.0 {
            self.accent_color()
        } else if pct < 90.0 {
            self.amber_color()
        } else {
            self.red_color()
        }
    }

    /// 历史图 CPU 折线(与进度条同源，避免图例/曲线双色系)
    #[inline]
    pub fn chart_cpu_color(&self) -> Color32 {
        self.metric_cpu_base_color()
    }

    /// 历史图内存折线(与进度条同源)
    #[inline]
    pub fn chart_mem_color(&self) -> Color32 {
        self.metric_mem_base_color()
    }

    /// 历史图磁盘折线(与进度条同源)
    #[inline]
    pub fn chart_disk_color(&self) -> Color32 {
        self.metric_disk_base_color()
    }

    /// 历史图网络下行(暗夜蓝，其它主题绿)
    #[inline]
    pub fn chart_net_rx_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgb(0x4a, 0x9e, 0xff) // #4a9eff
        } else {
            self.green_color()
        }
    }

    /// 历史图网络上行(暗夜绿，其它主题 accent)
    #[inline]
    pub fn chart_net_tx_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.green_color()
        } else {
            self.accent_color()
        }
    }

    /// 负载图 1 分钟
    #[inline]
    pub fn chart_load_1m_color(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.accent_color()
        } else {
            self.green_color()
        }
    }

    /// 负载图 5 分钟
    #[inline]
    pub fn chart_load_5m_color(&self) -> Color32 {
        self.amber_color()
    }

    /// 负载图 15 分钟
    #[inline]
    pub fn chart_load_15m_color(&self) -> Color32 {
        self.text_primary()
    }

    /// 终端区默认前景(暗色软灰，便于 bold 提亮后与正文区分；对齐 WT 软白分层)。
    pub fn terminal_default_fg(&self) -> Color32 {
        if self.is_light_theme() {
            self.text_primary()
        } else {
            // ~#A8A8A8：相对亮色/粗体 (~#DC+) 对比更明显；勿再抬到 #CCC。
            Color32::from_rgb(168, 168, 168)
        }
    }

    /// 提示行命令段相对默认前景亮度。
    pub fn terminal_command_dim_factor(&self) -> f32 {
        crate::terminal::style::TERMINAL_COMMAND_DIM_FACTOR
    }

    /// 非提示输出行相对默认前景亮度(默认不压暗)。
    pub fn terminal_output_dim_factor(&self) -> f32 {
        crate::terminal::style::TERMINAL_OUTPUT_DIM_FACTOR
    }

    /// FUNCTIONAL_SPEC §2.3.4：终端纵向滚动条宽度(px)。
    pub fn terminal_scroll_bar_width(&self) -> f32 {
        crate::terminal::style::TERMINAL_SCROLL_BAR_WIDTH
    }

    /// 终端滚动条轨道底色(设计稿 `rgba(255,255,255,0.06)`，随主题前景派生)。
    pub fn terminal_scroll_bar_track_fill(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 15)
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 15)
        } else {
            self.fg_high_alpha(crate::terminal::style::TERMINAL_SCROLL_BAR_TRACK_ALPHA)
        }
    }

    // ══════════════════════════════════════════════════════════════════════════
    // UI 样式令牌 — 调整颜色/间距/尺寸请优先改本节；业务代码勿写裸 RGB/RGBA
    // ══════════════════════════════════════════════════════════════════════════

    // ── 语义色(由主题色派生，随明暗主题变化) ──

    /// 面板 / 弹窗 / 底栏 / 右 dock 统一表面色(= `bg_window`)
    #[inline]
    pub fn color_panel_surface(&self) -> Color32 {
        self.bg_window_color()
    }

    /// ScrollArea、Multiline 的 `extreme_bg_color`(与面板底一致，避免灰条)
    #[inline]
    pub fn color_scroll_extreme_bg(&self) -> Color32 {
        self.bg_window_color()
    }

    /// 侧栏 / 右 dock / 弹窗等面板标题字色(与 [`color_panel_header_title`] 一致，保留别名)
    #[inline]
    pub fn color_section_title(&self) -> Color32 {
        self.color_panel_header_title()
    }

    /// 面板标题行文字(连接、新建会话、系统监控、命令片段等统一)
    #[inline]
    pub fn color_panel_header_title(&self) -> Color32 {
        self.text_primary()
    }

    /// 表单字段标签、弹窗次要标签(须亮于 hint、暗于输入正文)
    #[inline]
    pub fn color_form_label(&self) -> Color32 {
        if self.uses_solid_fg_palette() {
            self.text_secondary()
        } else {
            // 暗夜：勿用 fg_medium(50%)，否则与占位符灰度贴太近
            self.fg_high_alpha(200)
        }
    }

    /// 表单说明、占位提示(输入框 hint，须明显弱于 [`color_text_input_text`])
    #[inline]
    pub fn color_form_hint(&self) -> Color32 {
        if self.uses_modern_palette() {
            // 暗夜 ≈ #999：占位/说明须与已输入正文明显区分，又不能再暗到看不见
            self.fg_high_alpha(136)
        } else if self.uses_solid_fg_palette() {
            self.fg_low_color()
        } else {
            self.fg_high_alpha(88)
        }
    }

    /// 居中弹窗主标题(与 [`color_panel_header_title`] 一致)
    #[inline]
    pub fn color_modal_title(&self) -> Color32 {
        self.color_panel_header_title()
    }

    /// 连接列表前置图标
    #[inline]
    pub fn color_sidebar_icon(&self) -> Color32 {
        self.muted_secondary_text()
    }

    /// 在线会话次要状态字
    #[inline]
    pub fn color_status_online_muted(&self) -> Color32 {
        self.muted_tertiary_text()
    }

    /// 离线会话状态字
    #[inline]
    pub fn color_status_offline_muted(&self) -> Color32 {
        self.text_tertiary()
    }

    /// 统计/选中徽章淡底、片段筛选高亮底
    #[inline]
    pub fn color_chip_fill(&self) -> Color32 {
        if self.is_light_theme() {
            self.accent_alpha(76)
        } else if self.uses_solid_fg_palette() {
            self.accent_alpha(38)
        } else {
            self.fg_high_a64()
        }
    }

    /// 极淡块底(折叠区、表单分组底)
    #[inline]
    pub fn color_subtle_inset_fill(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 12)
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 10)
        } else {
            self.fg_high_alpha(8)
        }
    }

    /// 未勾选复选框填充(与输入框底一致，须在面板底上可见；勿用全透明)
    #[inline]
    pub fn color_checkbox_off_fill(&self) -> Color32 {
        self.color_text_input_fill()
    }

    /// 未勾选复选框描边色(比分割线略强，避免「只有悬停才看得见方框」)
    #[inline]
    pub fn color_checkbox_off_stroke_color(&self) -> Color32 {
        if self.is_light_theme() {
            self.stroke_input_color()
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 90)
        } else {
            self.fg_high_alpha(72)
        }
    }

    /// 未勾选复选框悬停底
    #[inline]
    pub fn color_checkbox_hover_fill(&self) -> Color32 {
        self.accent_alpha(28)
    }

    /// 勾选标记颜色(叠在 accent 底上)
    #[inline]
    pub fn color_checkbox_checkmark(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::WHITE
        } else {
            Color32::from_rgb(248, 250, 255)
        }
    }

    /// 复选框圆角
    #[inline]
    pub fn radius_checkbox(&self) -> f32 {
        3.0
    }

    /// Slider 滑轨底色(egui 用 `widgets.inactive.bg_fill` 绘制轨道)
    #[inline]
    pub fn color_slider_rail_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgb(0x3c, 0x3c, 0x3c) // #3c3c3c
        } else if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 52)
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 28)
        } else {
            self.fg_high_alpha(22)
        }
    }

    /// 底栏状态徽章底(贴 chrome 条；勿用 [`color_chip_fill`] 的 accent 淡紫)
    #[inline]
    pub fn color_status_chip_fill(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 10)
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 8)
        } else {
            self.fg_high_alpha(10)
        }
    }

    /// 面板标题条底(侧栏 / 右 dock / 居中弹窗共用)。
    /// 不是标签栏底：Linux 标签栏空区必须用 [`chrome_bar_fill`]，以免仍走旧 `bg_tab_bar`。
    #[inline]
    pub fn color_panel_header_band_fill(&self) -> Color32 {
        // 略深于面板正文(= surface_elevated / bg_tab_bar)，标题区与内容区有层次
        self.surface_elevated()
    }

    #[inline]
    pub fn color_modal_title_band_fill(&self) -> Color32 {
        // 与弹窗正文同色，仅靠底部分隔线分层，避免标题条/内容区灰阶打架
        self.color_panel_surface()
    }

    /// 标题条下分隔线(须强于 `color_tab_inactive_stroke`，暗夜勿用 7% 白边)
    #[inline]
    pub fn color_panel_header_divider(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.fg_high_alpha(12)
        } else if self.uses_solid_fg_palette() {
            self.divider_stroke_color()
        } else {
            Color32::from_rgb(72, 72, 92)
        }
    }

    /// 标签栏与终端之间的分隔线。
    /// 须不透明：此线在终端正文之后重画，半透明叠在终端底上会变成近黑细线（暗夜约 RGB 27,27,27）。
    /// 从 [`chrome_bar_fill`] 略抬/略压，与菜单、标签栏、左边图标栏同一套顶栏协调。
    #[inline]
    pub fn color_tab_bar_divider(&self) -> Color32 {
        let chrome = self.chrome_bar_fill();
        if self.is_light_theme() {
            Self::nudge_rgb(chrome, -16)
        } else {
            Self::nudge_rgb(chrome, 8)
        }
    }

    /// 弹窗标题下分隔线。与右 dock 标题发丝线同档(前景淡 alpha)，暗夜不用实色 `#2d2d2d`。
    #[inline]
    pub fn color_modal_header_divider(&self) -> Color32 {
        self.color_panel_header_divider()
    }

    /// 单行/多行输入框底色(相对面板略提亮，勿过亮以免描边显得粗)
    #[inline]
    pub fn color_text_input_fill(&self) -> Color32 {
        if self.is_light_theme() {
            let w = self.bg_window_color();
            Color32::from_rgb(
                w.r().saturating_sub(6),
                w.g().saturating_sub(6),
                w.b().saturating_sub(6),
            )
        } else if self.uses_solid_fg_palette() {
            if self.uses_modern_palette() {
                self.fg_high_alpha(8)
            } else {
                let w = self.bg_window_color();
                Color32::from_rgb(
                    w.r().saturating_add(10),
                    w.g().saturating_add(10),
                    w.b().saturating_add(10),
                )
            }
        } else {
            // 暗夜：实色阶梯 #151520 → #222236，比 fg_high_alpha 叠层更可辨
            Color32::from_rgb(34, 34, 52)
        }
    }

    /// 输入框描边(§10.2：1px)
    #[inline]
    pub fn color_text_input_stroke(&self) -> Color32 {
        if self.uses_solid_fg_palette() {
            self.stroke_input_color()
        } else {
            Color32::from_rgb(70, 70, 88)
        }
    }

    /// 表单实心输入框底色(凭证/表单弹窗统一)：暗夜 #1e1e1e，其它主题沿用输入框底
    #[inline]
    pub fn color_form_input_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgb(0x1e, 0x1e, 0x1e)
        } else {
            self.color_text_input_fill()
        }
    }

    /// 表单实心输入框描边(§10.2：1px)：暗夜 #3c3c3c，其它主题沿用输入框描边
    #[inline]
    pub fn color_form_input_stroke(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgb(0x3c, 0x3c, 0x3c)
        } else {
            self.color_text_input_stroke()
        }
    }

    /// 输入框正文色(须明显亮于 [`color_form_hint`] / egui 占位符)
    #[inline]
    pub fn color_text_input_text(&self) -> Color32 {
        if self.uses_solid_fg_palette() {
            self.text_primary()
        } else {
            // 暗夜：满强度白，避免与 gray_out(hint) 的占位符融在一起
            Color32::from_rgba_unmultiplied(255, 255, 255, 255)
        }
    }

    /// 输入框 Frame(圆角、内边距；当前统一实心底框，underline 路径保留可开关)
    pub fn frame_form_text_input(&self, focused: bool) -> egui::Frame {
        if self.uses_underline_inputs() {
            let _ = focused;
            return egui::Frame::NONE
                .fill(Color32::TRANSPARENT)
                .stroke(egui::Stroke::NONE)
                .inner_margin(egui::Margin {
                left: (0.0) as i8,
                right: (0.0) as i8,
                top: (self.spacing_search_input_y()) as i8,
                bottom: (self.spacing_search_input_y() + 2.0) as i8,
            });
        }
        self.frame_boxed_text_input(focused)
    }

    /// 始终有底+描边的输入框(AI 多行编辑器等；不受 underline 模式影响)
    pub fn frame_boxed_text_input(&self, focused: bool) -> egui::Frame {
        let stroke = if focused {
            egui::Stroke::new(self.stroke_width_panel().max(1.0), self.accent_color())
        } else {
            egui::Stroke::new(
                self.stroke_width_panel().max(1.0),
                self.color_text_input_stroke(),
            )
        };
        egui::Frame::NONE
            .fill(self.color_text_input_fill())
            .stroke(stroke)
            .corner_radius(self.radius_search_input())
            .inner_margin(egui::Margin::symmetric(self.spacing_search_input_x() as i8, self.spacing_search_input_y() as i8))
    }

    /// 面板标题行次要工具按钮底(≈ proto `.toolbar-btn.secondary`)
    #[inline]
    pub fn color_panel_toolbar_btn_fill(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 20)
        } else if self.uses_modern_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 28)
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 18)
        } else {
            self.fg_high_alpha(38)
        }
    }

    /// 弹窗描边色。
    ///
    /// 暗夜的面板线宽是 0，侧栏和 dock 保持无硬边框。居中弹窗会叠在同色窗口上
    /// (「关于」上的「软件更新」)，只靠填充分不出层次。线宽已是 1 物理像素，
    /// 暗夜用比次要按钮描边(α52)更淡的前景 alpha，避免 Retina 上仍像一道白框。
    #[inline]
    pub fn color_modal_stroke(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.fg_high_alpha(40)
        } else {
            self.panel_stroke_color()
        }
    }

    /// 居中弹窗外框描边：1 物理像素。不要再用逻辑 `1.0`(2× 上是 2 物理像素)。
    pub fn modal_stroke(&self, ctx: &egui::Context) -> egui::Stroke {
        egui::Stroke::new(self.hairline_width(ctx), self.color_modal_stroke())
    }

    /// 弹窗主按钮底
    #[inline]
    pub fn color_modal_primary_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.accent_dim_color()
        } else {
            self.accent_color()
        }
    }

    /// 弹窗主按钮悬停底(须明显亮于 [`color_modal_primary_fill`])
    #[inline]
    pub fn color_modal_primary_fill_hover(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.accent_color()
        } else {
            let c = self.accent_color();
            Color32::from_rgb(
                c.r().saturating_add(36),
                c.g().saturating_add(36),
                c.b().saturating_add(36),
            )
        }
    }

    /// 弹窗主按钮字(与 accent 底高对比)
    #[inline]
    pub fn color_modal_primary_text(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::WHITE
        } else {
            let a = self.accent_color();
            let lum =
                0.299 * f32::from(a.r()) + 0.587 * f32::from(a.g()) + 0.114 * f32::from(a.b());
            if lum > 136.0 {
                Color32::from_rgb(22, 28, 24)
            } else {
                Color32::WHITE
            }
        }
    }

    /// 弹窗次按钮字
    #[inline]
    pub fn color_modal_secondary_text(&self) -> Color32 {
        self.text_secondary()
    }

    /// 侧栏筛选芯片：未选中文字
    #[inline]
    pub fn color_filter_chip_inactive_text(&self) -> Color32 {
        self.muted_secondary_text()
    }

    /// 侧栏筛选芯片：选中文字
    #[inline]
    pub fn color_filter_chip_active_text(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.text_primary()
        } else if self.is_light_theme() || self.uses_solid_fg_palette() {
            self.accent_color()
        } else {
            self.accent_a128()
        }
    }

    /// 侧栏筛选芯片：选中底
    #[inline]
    pub fn color_filter_chip_active_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 22)
        } else {
            self.accent_alpha(51)
        }
    }

    /// Segmented Control 外槽(比面板略深)
    #[inline]
    pub fn color_segment_track(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 22)
        } else if self.uses_modern_palette() {
            Color32::from_rgb(16, 16, 16)
        } else {
            self.fg_high_alpha(10)
        }
    }

    /// Segmented Control 选中滑块
    #[inline]
    pub fn color_segment_thumb(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::WHITE
        } else if self.uses_modern_palette() {
            Color32::WHITE
        } else {
            self.accent_alpha(89)
        }
    }

    /// Segmented Control 滑块内文字
    #[inline]
    pub fn color_segment_thumb_text(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgb(20, 22, 26)
        } else if self.uses_modern_palette() {
            Color32::from_rgb(20, 20, 20)
        } else {
            self.text_primary()
        }
    }

    /// Segmented Control 未选中文字
    #[inline]
    pub fn color_segment_idle_text(&self) -> Color32 {
        self.text_secondary()
    }

    /// 工具栏 Button Group 长条底
    #[inline]
    pub fn color_button_group_fill(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 18)
        } else {
            self.fg_high_alpha(24)
        }
    }

    /// Button Group 项间竖分隔
    #[inline]
    pub fn color_button_group_divider(&self) -> Color32 {
        self.divider_stroke_color()
    }

    /// 无边框 inset 卡片底(暗夜用实色 bg_window，与连接列表同档；其它主题保持叠加)
    #[inline]
    pub fn color_inset_section_fill(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 10)
        } else if self.uses_modern_palette() {
            self.bg_window_color()
        } else {
            self.color_subtle_inset_fill()
        }
    }

    /// 表单下划线输入：idle 线色（约 40% 白；勿用 divider 的 4% 白，几乎看不见）。
    #[inline]
    pub fn color_input_underline_idle(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 102)
        } else {
            self.divider_stroke_color()
        }
    }

    /// 表单下划线输入：悬停线色（比 idle 更亮，提示可编辑）。
    #[inline]
    pub fn color_input_underline_hover(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 160)
        } else {
            self.color_input_underline_idle()
        }
    }

    /// 表单下划线输入：focus 线色
    #[inline]
    pub fn color_input_underline_focus(&self) -> Color32 {
        self.accent_color()
    }

    /// Segmented Control 外槽圆角
    #[inline]
    pub fn radius_segment_track(&self) -> f32 {
        12.0
    }

    /// Segmented Control 滑块圆角
    #[inline]
    pub fn radius_segment_thumb(&self) -> f32 {
        8.0
    }

    /// Segmented Control 槽内边距
    #[inline]
    pub fn spacing_segment_track_pad(&self) -> f32 {
        3.0
    }

    /// Segmented Control 项左右内边距
    #[inline]
    pub fn spacing_segment_item_x(&self) -> f32 {
        12.0
    }

    /// Button Group 内边距
    #[inline]
    pub fn spacing_button_group_pad(&self) -> f32 {
        4.0
    }

    /// 无边框 inset 分区卡片
    pub fn frame_inset_section(&self) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.color_inset_section_fill())
            .stroke(egui::Stroke::NONE)
            .corner_radius(egui::CornerRadius::same(self.radius_panel() as u8))
            .inner_margin(egui::Margin::symmetric(self.spacing_body_pad() as i8, self.spacing_body_pad() as i8))
    }

    /// modern 主题是否使用下划线输入样式。
    ///
    /// 2026-11-28 试用：暗夜下划线 idle 对比度接近 1:1，字段认不出来；
    /// UI-GUIDELINES §10.2 也写弹窗/偏好主路径优先 boxed。统一走实心底框。
    #[inline]
    pub fn uses_underline_inputs(&self) -> bool {
        false
    }

    /// egui 裸控件悬停底(暗夜中性灰，非 accent 紫)
    #[inline]
    pub fn color_widget_hover_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 16)
        } else {
            self.accent_alpha(38)
        }
    }

    /// egui 裸控件按下底
    #[inline]
    pub fn color_widget_active_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 22)
        } else {
            self.accent_color()
        }
    }

    /// 侧栏标题区图标按钮
    #[inline]
    pub fn color_sidebar_header_icon(&self) -> Color32 {
        self.muted_secondary_text()
    }

    /// 片段 team 标签字色
    #[inline]
    pub fn color_fragment_tag_text(&self) -> Color32 {
        // 片段标签统一用次级文字色(与暗夜设计稿一致)，不再在浅色/海洋/森林里变成链接蓝。
        self.text_secondary()
    }

    /// 片段 team 标签淡底
    #[inline]
    pub fn color_fragment_tag_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.color_overlay_fill_subtle()
        } else {
            self.accent_alpha(48)
        }
    }

    /// 终端内联选区高亮(画在字形之下)。
    /// 暗色用更实的浅底 + 深字，避免灰字压在浅灰选区上看不清。
    #[inline]
    pub fn color_terminal_selection(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgb(0xc8, 0xc8, 0xc8)
        } else {
            Color32::from_rgb(0x48, 0x48, 0x48)
        }
    }

    /// 终端选区内的字色（与 [`Self::color_terminal_selection`] 成对，保证对比度）。
    #[inline]
    pub fn color_terminal_selection_fg(&self) -> Color32 {
        // 透明 = 保留单元格原字色，仿 macOS 原生终端的中性灰选区
        Color32::TRANSPARENT
    }

    /// 终端块状光标(闪烁时绘制整格实心块)
    #[inline]
    pub fn color_terminal_cursor_block(&self) -> Color32 {
        if self.is_light_theme() {
            self.accent_color()
        } else {
            self.accent_a128()
        }
    }

    /// UI 文本拖选高亮底(勿用饱和 accent，否则 accent 色字会融进选区)
    #[inline]
    pub fn color_text_selection_bg(&self) -> Color32 {
        if self.is_light_theme() {
            self.accent_alpha(89)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 72)
        }
    }

    /// UI 文本拖选字色(无内嵌颜色的标签会采用)
    #[inline]
    pub fn color_text_selection_fg(&self) -> Color32 {
        if self.is_light_theme() {
            self.fg_high_color()
        } else {
            Color32::WHITE
        }
    }

    /// 会话标签强调色：有环境色标用色标；否则用主题 accent 系变体(与全局主题一致)。
    pub fn session_tab_accent_color(&self, session: &crate::core::SessionConfig) -> Color32 {
        if let Some((r, g, b)) = crate::core::session_color_tag_accent_rgb(session) {
            return Color32::from_rgb(r, g, b);
        }
        self.session_tab_accent_from_id(&session.id)
    }

    /// 无色标时：在 accent / accent_dim 附近取稳定变体，不引入彩虹色。
    ///
    /// 本机终端等无侧栏会话的标签也可直接用会话 id（如 `local:…`）取色。
    pub fn session_tab_accent_from_id(&self, session_id: &str) -> Color32 {
        let a = self.accent_color();
        let d = self.accent_dim_color();
        let mid = Color32::from_rgb(
            ((u16::from(a.r()) + u16::from(d.r())) / 2) as u8,
            ((u16::from(a.g()) + u16::from(d.g())) / 2) as u8,
            ((u16::from(a.b()) + u16::from(d.b())) / 2) as u8,
        );
        let soft = Color32::from_rgb(
            ((u16::from(a.r()) * 2 + 220) / 3) as u8,
            ((u16::from(a.g()) * 2 + 220) / 3) as u8,
            ((u16::from(a.b()) * 2 + 220) / 3) as u8,
        );
        let palette = [a, d, mid, soft];
        let mut h: u32 = 2166136261;
        for b in session_id.as_bytes() {
            h ^= u32::from(*b);
            h = h.wrapping_mul(16777619);
        }
        palette[(h as usize) % palette.len()]
    }

    /// 激活 Tab 底色(与终端区一致，整块标签可见)
    #[inline]
    pub fn color_tab_active_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.color_tab_inactive_fill()
        } else if self.is_light_theme() {
            // 浅色：当前标签用淡主色底，和未选中(白底+描边)一眼区分开。
            self.accent_dim_color()
        } else {
            self.bg_terminal_color()
        }
    }

    /// 未激活 Tab 默认底(标签形态，略强于透明)
    #[inline]
    pub fn color_tab_inactive_fill(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 32)
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 14)
        } else {
            self.fg_high_alpha(12)
        }
    }

    /// 未激活 Tab 悬停底
    #[inline]
    pub fn color_tab_inactive_hover_fill(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 48)
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 22)
        } else {
            self.fg_high_alpha(20)
        }
    }

    /// 未激活 Tab 描边(勾勒标签轮廓)
    #[inline]
    pub fn color_tab_inactive_stroke(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 64)
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 28)
        } else {
            self.fg_high_alpha(18)
        }
    }

    /// Tab 离线状态圆点
    #[inline]
    pub fn color_tab_offline_dot(&self) -> Color32 {
        self.text_tertiary()
    }

    /// 正文级次要字(弹窗说明、面板工具按钮)
    #[inline]
    pub fn color_body_text_muted(&self) -> Color32 {
        self.text_secondary()
    }

    /// 表格 / 列表非选中列头
    #[inline]
    pub fn color_table_header_inactive(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.text_secondary()
        } else {
            self.text_tertiary()
        }
    }

    /// 面板次要操作按钮(未禁用)文字
    #[inline]
    pub fn color_control_secondary_idle_text(&self) -> Color32 {
        if self.uses_modern_palette() && !self.is_light_theme() {
            // 纯白：半透明正文压在灰钮上会发糊
            Color32::WHITE
        } else if self.uses_modern_palette() {
            self.text_primary()
        } else {
            self.text_secondary()
        }
    }

    /// 面板次要操作按钮(未禁用)图标
    #[inline]
    pub fn color_control_secondary_idle_icon(&self) -> Color32 {
        self.color_control_secondary_idle_text()
    }

    /// 面板次要按钮悬停/按下时前景
    #[inline]
    pub fn color_control_secondary_active_text(&self) -> Color32 {
        if self.uses_modern_palette() && !self.is_light_theme() {
            Color32::WHITE
        } else {
            self.text_primary()
        }
    }

    /// 面板工具按钮常态浅底(略亮于面板，可辨认为按钮)
    #[inline]
    pub fn color_control_button_fill_idle(&self) -> Color32 {
        if self.uses_modern_palette() {
            if self.is_light_theme() {
                Color32::from_rgba_unmultiplied(0, 0, 0, 14)
            } else {
                // 不透明抬升面：半透明白叠暗底会变成「脏灰」，白字对比差
                Color32::from_rgb(56, 56, 56)
            }
        } else {
            self.color_panel_toolbar_btn_fill()
        }
    }

    /// 面板次要按钮常态底
    #[inline]
    pub fn color_control_secondary_fill_idle(&self) -> Color32 {
        self.color_control_button_fill_idle()
    }

    /// 面板次要按钮悬停底
    #[inline]
    pub fn color_control_secondary_fill_hover(&self) -> Color32 {
        if self.uses_modern_palette() {
            if self.is_light_theme() {
                Color32::from_rgba_unmultiplied(0, 0, 0, 22)
            } else {
                Color32::from_rgb(70, 70, 70)
            }
        } else {
            self.color_panel_toolbar_btn_fill().gamma_multiply(1.35)
        }
    }

    /// 面板次要按钮按下底
    #[inline]
    pub fn color_control_secondary_fill_pressed(&self) -> Color32 {
        if self.uses_modern_palette() {
            if self.is_light_theme() {
                Color32::from_rgba_unmultiplied(0, 0, 0, 30)
            } else {
                Color32::from_rgb(82, 82, 82)
            }
        } else {
            self.accent_alpha(51)
        }
    }

    /// 面板次要按钮禁用底
    #[inline]
    pub fn color_control_secondary_fill_disabled(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.color_subtle_inset_fill().gamma_multiply(0.5)
        } else {
            self.color_panel_toolbar_btn_fill()
                .gamma_multiply(self.color_control_secondary_disabled_fill_gamma())
        }
    }

    /// 面板次要按钮描边(暗夜也保留描边，避免幽灵文字按钮)
    #[inline]
    pub fn color_control_secondary_stroke(&self, enabled: bool) -> egui::Stroke {
        let c = if !enabled {
            self.color_text_input_stroke().gamma_multiply(0.5)
        } else if self.uses_modern_palette() && !self.is_light_theme() {
            // 略强于输入框描边，工具条按钮在深底上轮廓更清晰
            Color32::from_rgba_unmultiplied(255, 255, 255, 52)
        } else {
            self.color_text_input_stroke()
        };
        egui::Stroke::new(1.0, c)
    }

    /// 禁用控件文字/图标
    #[inline]
    pub fn color_control_disabled_text(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.text_secondary()
        } else {
            self.text_tertiary()
        }
    }

    /// 禁用主按钮底色(暗夜勿用 accent 淡底 + 灰字)
    #[inline]
    pub fn color_control_primary_disabled_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.color_subtle_inset_fill()
        } else {
            self.accent_alpha(89)
        }
    }

    /// 禁用次按钮底色相对 [`color_panel_toolbar_btn_fill`] 的 gamma 缩放
    #[inline]
    pub fn color_control_secondary_disabled_fill_gamma(&self) -> f32 {
        0.55
    }

    /// 更弱说明/标签(版本号、底栏统计、状态 chip)
    #[inline]
    pub fn color_caption_text(&self) -> Color32 {
        self.text_secondary()
    }

    /// 极淡嵌底(chip、kbd、关于页信息块)
    #[inline]
    pub fn color_overlay_fill_subtle(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 10)
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 12)
        } else {
            self.fg_high_a10()
        }
    }

    /// 状态栏工具图标默认字色(刻意弱于 caption，仅装饰性图标)
    #[inline]
    pub fn color_toolbar_glyph_idle(&self) -> Color32 {
        if self.is_light_theme() || self.uses_solid_fg_palette() {
            self.fg_low_color()
        } else {
            self.fg_high_alpha(31)
        }
    }

    /// 状态栏工具图标悬停字色
    #[inline]
    pub fn color_toolbar_glyph_hover(&self) -> Color32 {
        self.text_secondary()
    }

    /// Tab 外描边(与标签栏分隔)
    #[inline]
    pub fn color_tab_stroke(&self) -> Color32 {
        self.border_divider_color()
    }

    /// Tab 栏图标按钮字色(× / ＋)
    #[inline]
    pub fn color_tab_bar_icon(&self) -> Color32 {
        self.muted_secondary_text()
    }

    /// Tab 栏图标按钮悬停字色
    #[inline]
    pub fn color_tab_bar_icon_hover(&self) -> Color32 {
        self.fg_high_color()
    }

    /// Tab 栏图标按钮悬停底(亦用于弹窗 ×、侧栏图标等 `icon_hit_button`)
    #[inline]
    pub fn color_tab_bar_icon_btn_hover_fill(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 18)
        } else if self.uses_solid_fg_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 20)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 18)
        }
    }

    /// SFTP 文件列表区底色(表头 + 滚动列表，比面板略深)
    #[inline]
    pub fn color_file_list_bg(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgb(236, 238, 244)
        } else if self.uses_modern_palette() {
            self.color_panel_surface()
        } else {
            self.surface_terminal()
        }
    }

    /// SFTP 文件行 hover
    #[inline]
    pub fn color_sftp_row_hover(&self) -> Color32 {
        if self.uses_modern_palette() {
            Color32::from_rgba_unmultiplied(255, 255, 255, 14)
        } else {
            self.accent_alpha(30)
        }
    }

    /// SFTP 本机/远端分区容器底(modern：inset 卡片)
    #[inline]
    pub fn color_sftp_section_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            self.color_inset_section_fill()
        } else {
            self.color_subtle_inset_fill()
        }
    }

    /// SFTP 栏头 / 工具条底。暗夜里用标签栏那档更深的实色，和文件列表底拉开。
    #[inline]
    pub fn color_sftp_bar_fill(&self) -> Color32 {
        if self.uses_modern_palette() && !self.is_light_theme() {
            self.bg_tab_bar_color()
        } else if self.is_light_theme() {
            Self::lerp_rgb(self.color_panel_surface(), Color32::BLACK, 0.06)
        } else {
            self.color_sftp_toolbar_fill()
        }
    }

    /// 文件列表「名称 / 大小 / 修改时间」标题行底，比列表再亮一档。
    #[inline]
    pub fn color_sftp_column_header_fill(&self) -> Color32 {
        if self.uses_modern_palette() && !self.is_light_theme() {
            let w = self.bg_window_color();
            Color32::from_rgb(
                w.r().saturating_add(22),
                w.g().saturating_add(22),
                w.b().saturating_add(22),
            )
        } else if self.is_light_theme() {
            Self::lerp_rgb(self.color_panel_surface(), Color32::BLACK, 0.08)
        } else {
            self.color_sftp_toolbar_fill()
        }
    }

    /// SFTP 地址栏 / 工具条一体底(比面板略深，无线框)
    #[inline]
    pub fn color_sftp_toolbar_fill(&self) -> Color32 {
        if self.uses_modern_palette() {
            if self.is_light_theme() {
                Color32::from_rgba_unmultiplied(0, 0, 0, 10)
            } else {
                self.bg_terminal_color().gamma_multiply(0.72)
            }
        } else {
            self.color_sftp_section_fill()
        }
    }

    /// SFTP 工具条内按钮悬停「肉垫」
    #[inline]
    pub fn color_sftp_toolbar_action_hover(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 16)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 20)
        }
    }

    /// SFTP 幽灵提交按钮描边(「+ 创建」等)
    #[inline]
    pub fn color_sftp_ghost_btn_stroke(&self) -> Color32 {
        if self.is_light_theme() {
            Color32::from_rgba_unmultiplied(0, 0, 0, 28)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 20)
        }
    }

    /// SFTP 工具条内按钮圆角
    #[inline]
    pub fn radius_sftp_toolbar_action(&self) -> f32 {
        4.0
    }

    /// SFTP 工具条统一行高(上传行 / 地址栏 / 创建行对齐)
    #[inline]
    pub fn size_sftp_toolbar_row_h(&self) -> f32 {
        (self.size_control_btn_h() + self.spacing_xs() * 2.0)
            .max(self.font_size_control_input() + 6.0)
    }

    /// SFTP 地址栏 + 操作条(无描边圆角盒)
    pub fn frame_sftp_toolbar_band(&self) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.color_sftp_toolbar_fill())
            .corner_radius(egui::CornerRadius::same(self.radius_list_item() as u8))
            .inner_margin(egui::Margin::symmetric(self.spacing_sm() as i8, self.spacing_xs() as i8))
    }

    #[inline]
    pub fn sftp_section_stroke(&self) -> egui::Stroke {
        if self.uses_modern_palette() {
            egui::Stroke::NONE
        } else {
            egui::Stroke::new(1.0, self.border_divider_color())
        }
    }

    #[inline]
    pub fn sftp_list_viewport_stroke(&self) -> egui::Stroke {
        if self.uses_modern_palette() {
            egui::Stroke::NONE
        } else {
            egui::Stroke::new(1.0, self.border_divider_color())
        }
    }

    /// SFTP / 文件列表：名称列字号。暗夜 13，界面正文字体。
    #[inline]
    pub fn font_size_file_list_name(&self) -> f32 {
        if self.uses_modern_palette() {
            13.0
        } else {
            self.font_size_body()
        }
    }

    /// SFTP / 文件列表：大小、时间列字号。暗夜 11。
    #[inline]
    pub fn font_size_file_list_meta(&self) -> f32 {
        if self.uses_modern_palette() {
            11.0
        } else {
            self.font_size_caption()
        }
    }

    /// SFTP / 文件列表行高
    #[inline]
    pub fn size_file_list_row_h(&self) -> f32 {
        if self.uses_modern_palette() {
            30.0
        } else {
            24.0
        }
    }

    /// SFTP / 文件列表行内图标边长
    #[inline]
    pub fn size_file_list_icon(&self) -> f32 {
        16.0
    }

    /// 危险强调字(断开、删除提示等)。浅色压暗、非暗夜暗底提亮，勿固定暗夜浅粉。
    #[inline]
    pub fn color_danger_emphasis(&self) -> Color32 {
        self.color_status_negative_text()
    }

    /// 成功指标、在线数值。浅色压暗，小字在卡片上仍可读。
    #[inline]
    pub fn color_status_positive_text(&self) -> Color32 {
        if self.is_light_theme() {
            Self::lerp_rgb(self.green_color(), Color32::from_rgb(10, 60, 20), 0.35)
        } else {
            self.green_color()
        }
    }

    /// 警告强调字。浅色压暗，避免琥珀在白底上发飘。
    #[inline]
    pub fn color_status_warning_text(&self) -> Color32 {
        if self.is_light_theme() {
            Self::lerp_rgb(self.amber_color(), Color32::BLACK, 0.35)
        } else {
            self.amber_color()
        }
    }

    /// 失败 / 告警数值。
    #[inline]
    pub fn color_status_negative_text(&self) -> Color32 {
        if self.is_light_theme() {
            Self::lerp_rgb(self.red_color(), Color32::BLACK, 0.12)
        } else if self.uses_modern_palette() {
            self.red_color()
        } else {
            Self::lerp_rgb(self.red_color(), Color32::WHITE, 0.28)
        }
    }

    /// 主机卡选中底：状态色半透明叠在卡片上（勿 `gamma_multiply`，浅色会变成近黑块）。
    #[inline]
    pub fn color_status_selected_fill(&self, status: Color32) -> Color32 {
        let alpha = if self.is_light_theme() { 48 } else { 56 };
        Color32::from_rgba_unmultiplied(status.r(), status.g(), status.b(), alpha)
    }

    /// Ops / AI 工作台正文底（比 dock 面板沉一层）。
    #[inline]
    pub fn color_ops_canvas(&self) -> Color32 {
        if self.is_light_theme() {
            self.surface_body()
        } else {
            Self::nudge_rgb(self.surface_panel(), -10)
        }
    }

    /// Ops 次级条（汇总、计划页脚）。
    #[inline]
    pub fn color_ops_sub_fill(&self) -> Color32 {
        if self.is_light_theme() {
            Self::lerp_rgb(self.surface_body(), self.surface_panel(), 0.45)
        } else {
            Self::nudge_rgb(self.surface_panel(), -4)
        }
    }

    /// Ops 卡片（执行计划、批处理主机、助手气泡）。
    #[inline]
    pub fn color_ops_card_fill(&self) -> Color32 {
        if self.is_light_theme() {
            self.surface_panel()
        } else {
            Self::nudge_rgb(self.surface_panel(), 8)
        }
    }

    /// 偏好设置 / 右 dock 等抬升信息卡底色：暗色明显亮于面板一层，浅色用 elevated(或 subtle inset)。
    #[inline]
    pub fn color_elevated_card_fill(&self) -> Color32 {
        if self.is_light_theme() {
            let elevated = self.surface_elevated();
            if elevated == self.surface_panel() {
                self.color_subtle_inset_fill()
            } else {
                elevated
            }
        } else {
            // 比面板略抬一层；比原先 +16 更收，避免卡片边看起来发硬。
            Self::nudge_rgb(self.surface_panel(), 10)
        }
    }

    /// 主机控制台井。浅色用终端白底；暗色比画布再沉一层。
    #[inline]
    pub fn color_ops_console_fill(&self) -> Color32 {
        if self.is_light_theme() {
            self.surface_terminal()
        } else {
            Self::nudge_rgb(self.color_ops_canvas(), -14)
        }
    }

    /// 控制台命令行字色。
    #[inline]
    pub fn color_ops_console_cmd(&self) -> Color32 {
        if self.is_light_theme() {
            self.accent_color()
        } else {
            Self::lerp_rgb(self.accent_color(), Color32::WHITE, 0.35)
        }
    }

    /// 控制台异常行字色。
    #[inline]
    pub fn color_ops_console_error(&self) -> Color32 {
        self.color_status_negative_text()
    }

    /// 控制台普通行字色。
    #[inline]
    pub fn color_ops_console_text(&self) -> Color32 {
        self.text_secondary()
    }

    /// 控制台异常行淡底（半透明，叠在控制台井上）。
    #[inline]
    pub fn color_ops_console_error_bg(&self) -> Color32 {
        let err = self.red_color();
        let alpha = if self.is_light_theme() { 36 } else { 56 };
        Color32::from_rgba_unmultiplied(err.r(), err.g(), err.b(), alpha)
    }

    /// 过滤范围标签。与主 accent 区分，并保证在卡片上可读。
    #[inline]
    pub fn color_ops_filter_accent(&self) -> Color32 {
        let violet = Color32::from_rgb(168, 120, 235);
        if self.is_light_theme() {
            Self::lerp_rgb(violet, Color32::from_rgb(72, 32, 140), 0.55)
        } else {
            Self::lerp_rgb(violet, Color32::WHITE, 0.15)
        }
    }

    /// 监控告警块淡红底（向面板色混合，正文仍用 `text_primary`）。
    #[inline]
    pub fn color_alert_box_fill(&self) -> Color32 {
        let t = if self.is_light_theme() { 0.10 } else { 0.16 };
        Self::lerp_rgb(self.surface_panel(), self.red_color(), t)
    }

    /// 监控告警块描边。
    #[inline]
    pub fn color_alert_box_stroke(&self) -> Color32 {
        if self.is_light_theme() {
            Self::lerp_rgb(self.red_color(), Color32::BLACK, 0.2)
        } else {
            Self::lerp_rgb(self.red_color(), Color32::WHITE, 0.2)
        }
    }

    // ── 尺寸：底栏 / 弹窗 / Tab / 列表 ──

    /// 标题栏 / 工具条内嵌图标边长(×、排序、新建等，egui 逻辑点；图集 HiDPI 由纹理格负责)
    pub fn size_icon_glyph(&self) -> f32 {
        18.0
    }

    /// 底栏快捷按钮行高
    pub fn size_bottom_quick_bar_h(&self) -> f32 {
        44.0
    }

    /// 快捷栏与状态栏缝隙
    pub fn size_bottom_quick_status_gap(&self) -> f32 {
        3.0
    }

    /// 底栏总高(改造后仅单行状态栏)
    pub fn size_bottom_chrome_total_h(&self) -> f32 {
        self.status_bar_height()
    }

    /// 标题栏应用名(≈30% 白)
    #[inline]
    pub fn color_title_bar_app_name(&self) -> Color32 {
        self.text_secondary()
    }

    /// 标题栏 / 状态栏次要连接信息(≈20% / 12% 白)
    #[inline]
    pub fn color_title_bar_conn_info(&self) -> Color32 {
        self.muted_tertiary_text()
    }

    /// 状态栏连接文案(≈12% 白)
    #[inline]
    pub fn color_status_bar_conn(&self) -> Color32 {
        self.text_tertiary()
    }

    /// 底栏快捷文字按钮高
    pub fn size_bottom_quick_btn_h(&self) -> f32 {
        32.0
    }

    /// 搜索框 / 表单单行输入统一字号(与控件档一致，避免撑满输入框高度)
    pub fn font_size_control_input(&self) -> f32 {
        self.font_size_ui_control()
    }

    /// 次要 / 工具按钮统一字号(比正文小一档，减轻面板内按钮的生硬感)
    pub fn font_size_control_btn(&self) -> f32 {
        self.font_size_ui_control()
    }

    /// 搜索框、表单单行、标题栏工具、弹窗底栏按钮统一高度
    pub fn size_control_btn_h(&self) -> f32 {
        if self.uses_modern_palette() {
            26.0
        } else {
            28.0
        }
    }

    /// 表单 / 搜索输入框的行高。
    ///
    /// 输入框至少 28(「偏好设置」里那套输入框的实测基准)，而按钮标准行高 modern 只有 26；
    /// 两者并排时需要把按钮抬到这个值，否则同一行会出现 2px 高差。
    pub fn size_form_field_h(&self) -> f32 {
        self.size_control_btn_h().max(28.0)
    }

    /// AI 面板底部操作栏纯图标按钮边长(设计稿 28×28)
    pub fn size_ai_action_btn(&self) -> f32 {
        28.0
    }

    /// 次要按钮最小宽度(取消、刷新等)
    pub fn size_control_btn_min_w(&self) -> f32 {
        56.0
    }

    /// 主按钮最小宽度(保存并连接等)
    pub fn size_control_btn_min_w_primary(&self) -> f32 {
        96.0
    }

    /// 弹窗底栏按钮高(与 [`size_control_btn_h`] 一致)
    pub fn size_modal_footer_btn_h(&self) -> f32 {
        self.size_control_btn_h()
    }

    pub fn size_modal_footer_btn_min_w_secondary(&self) -> f32 {
        self.size_control_btn_min_w()
    }

    pub fn size_modal_footer_btn_min_w_primary(&self) -> f32 {
        self.size_control_btn_min_w_primary()
    }

    pub fn size_tab_min_w(&self) -> f32 {
        160.0
    }

    /// Tab 栏 × / ＋ 可点区域边长
    pub fn size_tab_bar_icon_btn(&self) -> f32 {
        20.0
    }

    /// Tab 行统一高度(内边距 + 图标区，保证 × / ＋ 垂直对齐)
    pub fn size_tab_bar_row_h(&self) -> f32 {
        self.spacing_tab_y() * 2.0 + self.size_tab_bar_icon_btn()
    }

    pub fn size_tab_min_h(&self) -> f32 {
        self.size_tab_bar_row_h()
    }

    pub fn size_sidebar_filter_chip_h(&self) -> f32 {
        20.0
    }

    /// 侧栏标题行控件统一高度(对齐原型 sidebar-add 18px 量级)
    pub fn size_sidebar_header_control_h(&self) -> f32 {
        20.0
    }

    /// 侧栏标题行：＋ / − 方形按钮边长(原型 18px)
    pub fn size_sidebar_header_icon(&self) -> f32 {
        18.0
    }

    /// 排序下拉宽度(容纳「最近连接」单行)
    pub fn size_sidebar_sort_combo_w(&self) -> f32 {
        96.0
    }

    /// 侧栏区段标题「连接」
    pub fn font_size_sidebar_section(&self) -> f32 {
        self.font_size_section_title()
    }

    /// 侧栏控件统一字号：搜索框、排序下拉
    pub fn font_size_sidebar_control(&self) -> f32 {
        self.font_size_control_input()
    }

    /// 侧栏 ＋/− 图标字号
    pub fn font_size_sidebar_icon_glyph(&self) -> f32 {
        13.0
    }

    pub fn spacing_sidebar_search_outer(&self) -> egui::Margin {
        egui::Margin {
                left: (self.spacing_panel_title_pad_x()) as i8,
                right: (self.spacing_panel_title_pad_x()) as i8,
                top: (4.0) as i8,
                bottom: (6.0) as i8,
            }
    }

    pub fn spacing_sidebar_filter_outer(&self) -> egui::Margin {
        egui::Margin {
                left: (self.spacing_panel_title_pad_x()) as i8,
                right: (self.spacing_panel_title_pad_x()) as i8,
                top: (0.0) as i8,
                bottom: (6.0) as i8,
            }
    }

    pub fn size_session_list_row_h(&self) -> f32 {
        // 名称 + 主机两行；CJK 行盒高于字号，须留足高度，否则选中底盖不住字。
        let name_h = self.font_size_connection_name() * 1.35;
        let host_h = self.font_size_caption().max(10.0) * 1.3;
        let pad = self.spacing_list_item_y() * 2.0;
        (name_h + host_h + pad).ceil().max(46.0)
    }

    /// 终端列底部内嵌查找条高度(单行：输入 + 导航 + 命中计数)
    pub fn size_terminal_search_bar_h(&self) -> f32 {
        36.0
    }

    pub fn size_sidebar_search_inset_x(&self) -> f32 {
        2.0
    }

    pub fn size_sidebar_search_inset_y(&self) -> f32 {
        4.0
    }

    /// 右 dock / 片段面板标题行：工具按钮与关闭 × 统一高度(略大于 Tab ×，便于点中)
    pub fn size_panel_header_control_h(&self) -> f32 {
        24.0
    }

    /// 面板 / dock 标题行总高(与终端 Tab 条 [`size_tab_bar_row_h`] 一致)
    pub fn size_panel_header_row_h(&self) -> f32 {
        self.size_tab_bar_row_h()
    }

    /// 标题行上下内边距(dock 标题行由 [`dock_header_horizontal`] 固定总高，此处为 0)
    pub fn spacing_panel_header_pad_y(&self) -> f32 {
        0.0
    }

    #[inline]
    pub fn size_fragment_panel_header_btn_h(&self) -> f32 {
        self.size_panel_header_control_h()
    }

    /// 标题行工具按钮字号(排序 / 新建等统一)
    pub fn font_size_panel_header_control(&self) -> f32 {
        self.font_size_control_btn()
    }

    /// 标题行工具按钮水平内边距
    pub fn spacing_panel_header_btn_pad_x(&self) -> f32 {
        self.spacing_search_input_x()
    }

    /// 面板主/次按钮文字左右内边距(略宽于搜索框，避免字贴边)。
    #[inline]
    pub fn spacing_control_btn_pad_x(&self) -> f32 {
        14.0
    }

    /// 标题行工具按钮最小宽度(短标签兜底)
    pub fn size_panel_header_btn_min_w(&self) -> f32 {
        self.font_size_panel_header_control() * 2.0 + self.spacing_panel_header_btn_pad_x() * 2.0
    }

    /// 片段面板筛选芯片行高(与标题行控件对齐)
    pub fn size_panel_filter_chip_h(&self) -> f32 {
        self.size_sidebar_filter_chip_h()
    }

    /// 片段面板分类筛选芯片固定宽度上限：dock 拉宽时按钮不应跟着撑开。
    pub fn size_panel_filter_chip_max_w(&self) -> f32 {
        72.0
    }

    pub fn size_bottom_tool_btn_fragment_w(&self) -> f32 {
        108.0
    }

    pub fn size_bottom_tool_btn_default_w(&self) -> f32 {
        88.0
    }

    pub fn size_title_menu_btn_w(&self) -> f32 {
        56.0
    }

    pub fn size_title_menu_btn_h(&self) -> f32 {
        18.0
    }

    pub fn size_fragment_var_field_min_h(&self) -> f32 {
        28.0
    }

    pub fn spacing_modal_content_x(&self) -> f32 {
        16.0
    }

    pub fn spacing_modal_content_y(&self) -> f32 {
        // #540：与左右一样锁定 16px，避免对话框上下比左右更紧。
        16.0
    }

    pub fn spacing_modal_header_after_title(&self) -> f32 {
        8.0
    }

    pub fn spacing_modal_header_after_sep(&self) -> f32 {
        12.0
    }

    pub fn spacing_tab_bar_inner_y(&self) -> f32 {
        6.0
    }

    pub fn spacing_monitor_alert_inner(&self) -> f32 {
        4.0
    }

    /// 片段变量弹窗正文字号
    pub fn font_size_fragment_dialog_body(&self) -> f32 {
        self.font_size_body()
    }

    /// 片段变量弹窗说明/字段标签
    pub fn font_size_fragment_dialog_caption(&self) -> f32 {
        self.font_size_form_label()
    }

    /// 片段变量等宽预览字号
    pub fn font_size_fragment_dialog_mono(&self) -> f32 {
        self.font_size_body()
    }

    /// 监控「网络速率」等小节标题
    pub fn font_size_monitor_section(&self) -> f32 {
        self.font_size_body()
    }

    /// 空状态 / 占位大标题
    pub fn font_size_empty_state(&self) -> f32 {
        19.0
    }

    /// 关于页产品名、空状态副标题等
    pub fn font_size_prominent(&self) -> f32 {
        17.0
    }

    // ── 边距 / Frame 工厂(egui Frame，非业务布局) ──

    pub fn margin_sidebar_title(&self) -> egui::Margin {
        egui::Margin::symmetric(
            self.spacing_panel_title_pad_x() as i8,
            self.spacing_panel_title_pad_y() as i8,
        )
    }

    /// 弹窗内容区内边距
    pub fn frame_modal_content(&self) -> egui::Frame {
        egui::Frame::NONE.inner_margin(self.margin_modal_content())
    }

    /// 左连接栏 / 右 dock 外框(§7 圆角 6px + 半透明描边)
    pub fn frame_region_panel(&self) -> egui::Frame {
        self.frame_region_panel_rounding(egui::CornerRadius::same(self.radius_panel() as u8))
    }

    /// 贴底栏的侧栏/面板：顶角与底角均不圆(与终端 Tab 条顶缘齐平)
    pub fn frame_region_panel_flush_bottom(&self) -> egui::Frame {
        self.frame_region_panel_rounding(egui::CornerRadius::ZERO)
    }

    fn frame_region_panel_rounding(&self, rounding: egui::CornerRadius) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.color_panel_surface())
            .stroke(self.panel_stroke())
            .corner_radius(rounding)
            .inner_margin(self.region_content_margin())
    }

    /// 终端列外框：顶部与 Tab 条平齐(无上圆角)，底部圆角；外框描边由 [`crate::ui::chrome::paint_rect_border_ltr`] 单独绘制。
    pub fn frame_terminal_column(&self) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.bg_terminal_color())
            .corner_radius(egui::CornerRadius {
                nw: 0,
                ne: 0,
                sw: self.radius_panel() as u8,
                se: self.radius_panel() as u8,
            })
            .inner_margin(egui::Margin::ZERO)
    }

    /// 顶栏 / 底栏 Panel 内边距(水平留白 + 垂直居中余量，避免字形被裁切)
    pub fn margin_chrome_bar(&self) -> egui::Margin {
        egui::Margin::symmetric(self.spacing_status_bar_x() as i8, 0)
    }

    pub fn margin_status_chip(&self) -> egui::Margin {
        egui::Margin::symmetric(6, 2)
    }

    /// 居中弹窗外框(发丝描边画外侧，标题条盖内侧半像素)
    pub fn frame_modal_window(&self, ctx: &egui::Context) -> egui::Frame {
        let stroke = self.modal_stroke(ctx);
        let inset = if self.stroke_width_panel() > 0.0 {
            0
        } else {
            stroke.width as i8
        };
        egui::Frame::NONE
            .fill(self.color_panel_surface())
            .stroke(stroke)
            .corner_radius(egui::CornerRadius::same(self.radius_window() as u8))
            .inner_margin(egui::Margin::same(inset))
    }

    /// 弹窗内容区内边距
    pub fn margin_modal_content(&self) -> egui::Margin {
        egui::Margin::symmetric(
            self.spacing_modal_content_x() as i8,
            self.spacing_modal_content_y() as i8,
        )
    }

    pub fn margin_monitor_alert_box(&self) -> egui::Margin {
        egui::Margin::symmetric(10, 8)
    }

    /// 状态徽章(底栏连接、通知、片段统计等)
    pub fn frame_status_chip(&self) -> egui::Frame {
        let border = self.divider_stroke_color();
        egui::Frame::NONE
            .fill(self.color_status_chip_fill())
            .stroke(egui::Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(border.r(), border.g(), border.b(), border.a() / 2),
            ))
            .corner_radius(egui::CornerRadius::ZERO)
            .inner_margin(self.margin_status_chip())
    }

    /// 信息标签(连接元信息、分组名、弹窗标题条等，比 status_chip 略显眼)
    pub fn frame_label_tag(&self) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.color_chip_fill())
            .stroke(egui::Stroke::new(1.0, self.color_tab_inactive_stroke()))
            .corner_radius(egui::CornerRadius::same(self.radius_category() as u8))
            .inner_margin(self.margin_status_chip())
    }

    /// 面板标题行底带(侧栏 / 右 dock / 弹窗共用内边距与底色)
    pub fn frame_panel_header_band(&self) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.color_panel_header_band_fill())
            // 标题带只负责底色；分隔线由 `panel_header_divider` 单独绘制，
            // 避免与外层 dock 圆角描边在左上角叠加出白色接缝。
            .stroke(egui::Stroke::NONE)
            .corner_radius(egui::CornerRadius::ZERO)
            .inner_margin(egui::Margin {
                left: (self.spacing_panel_title_pad_x()) as i8,
                right: (self.spacing_panel_title_pad_x()) as i8,
                top: (0.0) as i8,
                bottom: (0.0) as i8,
            })
    }

    /// 弹窗标题行底带(与正文同色；仅顶部圆角，底部分隔线由 [`crate::ui::chrome::modal_header`] 绘制)
    pub fn frame_modal_title_band(&self) -> egui::Frame {
        let r = self.radius_list_item();
        egui::Frame::NONE
            .fill(self.color_modal_title_band_fill())
            .stroke(egui::Stroke::NONE)
            .corner_radius(egui::CornerRadius {
                nw: r as u8,
                ne: r as u8,
                sw: 0,
                se: 0,
            })
            .inner_margin(egui::Margin::symmetric(
                self.spacing_panel_title_pad_x() as i8,
                6,
            ))
    }

    /// 右 dock Foreground 标题带：抵消 [`right_dock_content_margin`]，横向铺满 dock 壳层。
    pub fn frame_right_dock_header_band(&self) -> egui::Frame {
        let px = self.spacing_right_dock_pad_x();
        let py = self.spacing_right_dock_pad_y();
        let mut band = self.frame_panel_header_band().outer_margin(egui::Margin {
                left: (-px) as i8,
                right: (-px) as i8,
                top: (-py) as i8,
                bottom: (0.0) as i8,
            });
        if !self.uses_modern_palette() {
            band = band.stroke(egui::Stroke::new(1.0, self.color_panel_header_divider()));
        }
        band
    }

    /// 监控告警汇总块
    pub fn frame_monitor_alert(&self) -> egui::Frame {
        egui::Frame::NONE
            .fill(self.color_alert_box_fill())
            .stroke(egui::Stroke::new(1.0, self.color_alert_box_stroke()))
            .corner_radius(self.radius_panel())
            .inner_margin(self.margin_monitor_alert_box())
    }

    pub fn vec2_tab_min_size(&self) -> egui::Vec2 {
        egui::vec2(self.size_tab_min_w(), self.size_tab_min_h())
    }

    pub fn vec2_modal_footer_secondary(&self) -> egui::Vec2 {
        egui::vec2(
            self.size_modal_footer_btn_min_w_secondary(),
            self.size_modal_footer_btn_h(),
        )
    }

    pub fn vec2_modal_footer_primary(&self) -> egui::Vec2 {
        egui::vec2(
            self.size_modal_footer_btn_min_w_primary(),
            self.size_modal_footer_btn_h(),
        )
    }

    // ── 字体大小(Token v2：全局 +1px，保持相对比例) ──

    /// 10px — 角标 / team 标签
    pub fn font_size_tag(&self) -> f32 {
        10.0
    }

    /// 11px — 元信息、统计、偏好分组小标题、片段命令、筛选芯片
    pub fn font_size_caption(&self) -> f32 {
        11.0
    }

    /// 12px — 菜单、搜索、状态栏、表单标签、区段标题、侧栏「连接」
    pub fn font_size_ui_control(&self) -> f32 {
        12.0
    }

    /// 13px — 正文、连接名、Tab、片段标题、表单输入
    pub fn font_size_body(&self) -> f32 {
        13.0
    }

    /// 14px — 终端输出、标题栏主文
    pub fn font_size_terminal(&self) -> f32 {
        14.0
    }

    /// 15px — 右 dock 大标题(监控、Git 等)
    pub fn font_size_dock_title(&self) -> f32 {
        15.0
    }

    /// 13px — 面板标题行(侧栏「连接」、右 dock、居中弹窗「新建会话」等，统一)
    pub fn font_size_panel_header_title(&self) -> f32 {
        self.font_size_body()
    }

    /// 居中弹窗主标题(与 [`font_size_panel_header_title`] 一致)
    pub fn font_size_modal_title(&self) -> f32 {
        self.font_size_panel_header_title()
    }

    pub fn font_size_title_bar(&self) -> f32 {
        self.font_size_terminal()
    }
    pub fn font_size_title_bar_info(&self) -> f32 {
        self.font_size_ui_control()
    }
    /// 偏好设置等 UPPERCASE 分组标题
    pub fn font_size_panel_title(&self) -> f32 {
        self.font_size_caption()
    }
    pub fn font_size_section_title(&self) -> f32 {
        self.font_size_ui_control()
    }
    pub fn font_size_form_label(&self) -> f32 {
        self.font_size_ui_control()
    }
    pub fn font_size_connection_name(&self) -> f32 {
        self.font_size_body()
    }
    pub fn font_size_connection_meta(&self) -> f32 {
        self.font_size_caption()
    }
    pub fn font_size_fragment_title(&self) -> f32 {
        self.font_size_body()
    }
    pub fn font_size_fragment_cmd(&self) -> f32 {
        self.font_size_caption()
    }
    pub fn font_size_fragment_stats(&self) -> f32 {
        self.font_size_caption()
    }
    /// 片段列表行右侧分类/标签(与统计同级，便于与标题行对齐)
    pub fn font_size_fragment_tag(&self) -> f32 {
        self.font_size_caption()
    }
    /// 标题行额外行高(标题与标签垂直居中)
    pub fn spacing_fragment_title_line_pad(&self) -> f32 {
        2.0
    }
    /// 片段列表行最小高度(由三行字号 + 行距 + 内边距派生)
    pub fn size_fragment_list_row_min_h(&self) -> f32 {
        let gap = self.spacing_fragment_row_line_gap();
        self.spacing_fragment_row_pad_y() * 2.0
            + self
                .font_size_fragment_title()
                .max(self.font_size_fragment_tag())
            + self.spacing_fragment_title_line_pad()
            + gap
            + self.font_size_fragment_cmd()
            + gap
            + self.font_size_fragment_stats()
    }
    /// 片段列表主栏最小宽度(保证标题/命令至少可见)
    pub fn size_fragment_list_main_min_w(&self) -> f32 {
        self.font_size_fragment_title() * 5.0
    }
    /// 片段列表标签列最多占内容区宽度比例(§5 列表)
    pub fn fragment_list_tag_max_width_frac(&self) -> f32 {
        0.45
    }
    pub fn font_size_tab_label(&self) -> f32 {
        self.font_size_body()
    }
    pub fn font_size_tab_bar_icon(&self) -> f32 {
        15.0
    }
    pub fn font_size_search_input(&self) -> f32 {
        self.font_size_control_input()
    }
    pub fn font_size_menu_item(&self) -> f32 {
        self.font_size_ui_control()
    }

    /// 菜单项标题与右侧快捷键之间的最小空隙
    pub fn spacing_menu_shortcut_gap(&self) -> f32 {
        16.0
    }
    pub fn font_size_status_bar(&self) -> f32 {
        self.font_size_ui_control()
    }
    pub fn font_size_status_bar_stats(&self) -> f32 {
        self.font_size_status_bar()
    }
    pub fn font_size_restore_btn(&self) -> f32 {
        self.font_size_caption()
    }
    pub fn font_size_tool_btn(&self) -> f32 {
        self.font_size_body()
    }
    pub fn font_size_category_label(&self) -> f32 {
        self.font_size_caption()
    }

    // ── 间距系统(按设计规范 §8) ──
    pub fn spacing_panel_gap(&self) -> f32 {
        6.0
    } // 面板间 gap

    /// Dock 标题区分隔线到首行控件(搜索框等)
    #[inline]
    pub fn spacing_dock_section_gap(&self) -> f32 {
        if self.uses_modern_palette() {
            12.0
        } else {
            8.0
        }
    }

    /// Dock 内相邻控件行(搜索框 ↔ 芯片 ↔ 工具按钮)
    #[inline]
    pub fn spacing_dock_control_gap(&self) -> f32 {
        if self.uses_modern_palette() {
            10.0
        } else {
            6.0
        }
    }

    /// Dock 监控等指标行间距
    #[inline]
    pub fn spacing_dock_metric_row_gap(&self) -> f32 {
        if self.uses_modern_palette() {
            10.0
        } else {
            6.0
        }
    }

    pub fn spacing_panel_title_pad_x(&self) -> f32 {
        6.0
    } // 面板标题左右 padding(收紧)
    pub fn spacing_panel_title_pad_y(&self) -> f32 {
        self.spacing_panel_header_pad_y()
    } // 面板标题上下 padding(与 Tab 条对齐)
    pub fn spacing_panel_content_x(&self) -> f32 {
        4.0
    } // 面板内容左右 padding
    pub fn spacing_panel_content_y(&self) -> f32 {
        4.0
    } // 面板内容上下 padding
    pub fn spacing_search_area_x(&self) -> f32 {
        8.0
    } // 搜索框区域左右 padding
    pub fn spacing_search_area_y(&self) -> f32 {
        6.0
    } // 搜索框区域上下 padding
    pub fn spacing_search_input_x(&self) -> f32 {
        6.0
    } // 搜索框输入左右 padding(收紧)
    pub fn spacing_search_input_y(&self) -> f32 {
        6.0
    } // 搜索框输入上下 padding(略增，避免字顶满框)
    pub fn spacing_list_item_x(&self) -> f32 {
        10.0
    } // 列表条目左右 padding
    pub fn spacing_list_item_y(&self) -> f32 {
        5.0
    } // 列表条目上下 padding
    pub fn spacing_list_item_gap(&self) -> f32 {
        if self.uses_modern_palette() {
            4.0
        } else {
            1.0
        }
    }
    /// 片段列表行左右内边距
    pub fn spacing_fragment_row_pad_x(&self) -> f32 {
        self.spacing_list_item_x()
    }
    /// 片段列表行上下内边距
    pub fn spacing_fragment_row_pad_y(&self) -> f32 {
        self.spacing_list_item_y()
    }
    /// 片段列表主栏与右侧标签列间距
    pub fn spacing_fragment_row_tag_gap(&self) -> f32 {
        self.spacing_panel_gap()
    }
    /// 片段列表行内标题/命令/统计行间距
    pub fn spacing_fragment_row_line_gap(&self) -> f32 {
        self.spacing_sm()
    }
    /// 片段标签列文字左右留白(用于测量列宽)
    pub fn spacing_fragment_tag_inner_x(&self) -> f32 {
        self.spacing_search_input_x() * 0.5
    }
    pub fn spacing_tab_x(&self) -> f32 {
        14.0
    } // Tab 左右 padding
    pub fn spacing_tab_y(&self) -> f32 {
        4.0
    } // Tab 上下 padding
    pub fn spacing_tab_dot_text(&self) -> f32 {
        6.0
    } // Tab 圆点与文字间距
    pub fn spacing_tab_icon_gap(&self) -> f32 {
        4.0
    } // Tab 标题与 × 间距(紧跟文案)
    pub fn spacing_terminal_pad_x(&self) -> f32 {
        4.0
    } // 终端滚动区左右 padding
    pub fn spacing_terminal_pad_y(&self) -> f32 {
        8.0
    } // 终端滚动区上下 padding
    /// 主工作区左栏 / 右 dock 外框内容区内边距
    pub fn spacing_region_pad_x(&self) -> f32 {
        8.0
    }
    pub fn spacing_region_pad_y(&self) -> f32 {
        8.0
    }
    /// 右 dock 正文区内边距(比通用 region 更紧凑)
    pub fn spacing_right_dock_pad_x(&self) -> f32 {
        // #540：侧栏内容区左右内边 16px（标题带用负外边抵消，仍铺到壳层边缘）。
        16.0
    }
    pub fn spacing_right_dock_pad_y(&self) -> f32 {
        // #540：侧栏内容区上下内边 16px；标题带顶边同样抵消，保持贴齐壳层顶。
        16.0
    }
    /// 左栏｜终端｜右栏之间的缝隙(露出 Central 底色)
    pub fn spacing_region_gap(&self) -> f32 {
        6.0
    }
    /// 右 dock 与终端、相邻 dock 之间的 `bg_body` 缝宽(独立于 [`spacing_region_gap`])。
    pub fn spacing_dock_gap(&self) -> f32 {
        3.0
    }
    /// 右 dock 面板与窗口右缘缝宽(细缝即可；小于 [`spacing_work_area_pad`])
    pub fn spacing_right_dock_screen_inset(&self) -> f32 {
        // 统一左/右列宽：右 dock 不再额外吃掉可视宽度
        0.0
    }
    /// 主工作区相对 `central_work_rect` 的外圈内边距。
    pub fn spacing_work_area_pad(&self) -> f32 {
        4.0
    }

    /// 右 `SidePanel` 外框：在屏右缘留出 `bg_body` 缝(仅 `right` 非零)
    pub fn margin_right_dock_screen_outer(&self) -> egui::Margin {
        let g = self.spacing_right_dock_screen_inset();
        egui::Margin {
                left: (0.0) as i8,
                right: (g) as i8,
                top: (0.0) as i8,
                bottom: (0.0) as i8,
            }
    }

    pub fn region_content_margin(&self) -> egui::Margin {
        egui::Margin::symmetric(self.spacing_region_pad_x() as i8, 0)
    }

    pub fn right_dock_content_margin(&self) -> egui::Margin {
        egui::Margin::symmetric(
            self.spacing_right_dock_pad_x() as i8,
            self.spacing_right_dock_pad_y() as i8,
        )
    }

    pub fn terminal_content_margin(&self) -> egui::Margin {
        // 底边勿留大 padding：会与 PTY 行高取整余量叠成「多一空行」。
        egui::Margin {
                left: (self.spacing_terminal_pad_x()) as i8,
                right: (self.spacing_terminal_pad_x()) as i8,
                top: (2.0) as i8,
                bottom: (0.0) as i8,
            }
    }
    pub fn spacing_card_x(&self) -> f32 {
        8.0
    } // 卡片左右 padding
    pub fn spacing_card_y(&self) -> f32 {
        7.0
    } // 卡片上下 padding
    /// 设置卡片内相邻行的间距。现代 / 经典共用，避免各自写死像素后对不齐。
    pub fn spacing_card_row(&self) -> f32 {
        4.0
    }
    pub fn spacing_status_bar_x(&self) -> f32 {
        14.0
    } // 状态栏左右 padding
    pub fn spacing_status_bar_y(&self) -> f32 {
        4.0
    } // 状态栏上下 padding
    pub fn spacing_status_left_gap(&self) -> f32 {
        8.0
    } // 状态栏左侧 gap
    pub fn spacing_status_right_gap(&self) -> f32 {
        4.0
    } // 状态栏右侧 gap
    pub fn spacing_tool_btn_gap(&self) -> f32 {
        3.0
    } // 工具按钮间距
    /// 右 dock 标题行「＋ / ×」距面板右缘(避免贴边被裁切)
    pub fn spacing_dock_panel_trailing_pad(&self) -> f32 {
        4.0
    }
    /// 筛选芯片行与排序按钮间距
    pub fn spacing_filter_sort_gap(&self) -> f32 {
        8.0
    }
    pub fn spacing_title_bar_x(&self) -> f32 {
        16.0
    } // 标题栏左右 padding
    /// 顶栏菜单行左内边距(macOS 系统已占左侧，窗口内菜单更靠左)
    pub fn spacing_menu_bar_left(&self) -> f32 {
        #[cfg(target_os = "macos")]
        {
            return 6.0;
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.spacing_title_bar_x()
        }
    }
    /// 顶栏「终端 / 视图 / 工具 / 帮助」之间的空隙
    pub fn spacing_menu_bar_gap(&self) -> f32 {
        14.0
    }
    pub fn spacing_title_bar_y(&self) -> f32 {
        10.0
    } // 标题栏上下 padding
    pub fn spacing_body_pad(&self) -> f32 {
        8.0
    } // 主区域 body padding

    // ── 圆角系统(按设计规范 §7) ──
    pub fn radius_window(&self) -> f32 {
        10.0
    } // 窗口
    pub fn radius_panel(&self) -> f32 {
        if self.uses_modern_palette() {
            8.0
        } else {
            6.0
        }
    }
    pub fn radius_list_item(&self) -> f32 {
        if self.uses_modern_palette() {
            6.0
        } else {
            4.0
        }
    }
    pub fn radius_card(&self) -> f32 {
        4.0
    } // 片段卡片
    pub fn radius_search_input(&self) -> f32 {
        if self.uses_modern_palette() {
            6.0
        } else {
            4.0
        }
    }
    pub fn radius_status_btn(&self) -> f32 {
        3.0
    } // 状态栏按钮
    pub fn radius_tag(&self) -> f32 {
        3.0
    } // 标签(team/personal)
    pub fn radius_category(&self) -> f32 {
        3.0
    } // 分类标签
    /// 终端会话标签：上圆下方，与主题无关(暗色/浅色一致)。
    pub fn tab_rounding(&self) -> egui::CornerRadius {
        let r = self.radius_category() as u8;
        egui::CornerRadius {
            nw: r,
            ne: r,
            sw: 0,
            se: 0,
        }
    }
    pub fn radius_restore_btn(&self) -> f32 {
        3.0
    } // 复原按钮
    /// 标题栏红绿灯圆点半径(直径 11px，与原型 `.dot` 一致)
    pub fn radius_traffic_light(&self) -> f32 {
        5.5
    }

    // ── 向后兼容别名 ──
    pub fn font_size_small(&self) -> f32 {
        self.font_size_caption()
    }
    pub fn font_size_normal(&self) -> f32 {
        self.font_size_body()
    }
    pub fn font_size_medium(&self) -> f32 {
        self.font_size_terminal()
    }
    pub fn font_size_large(&self) -> f32 {
        self.font_size_title_bar()
    }
    pub fn font_size_xl(&self) -> f32 {
        self.font_size_dock_title()
    }

    pub fn spacing_xs(&self) -> f32 {
        2.0
    }
    pub fn spacing_sm(&self) -> f32 {
        self.spacing_search_input_y()
    }
    pub fn spacing_md(&self) -> f32 {
        self.spacing_body_pad()
    }
    pub fn spacing_lg(&self) -> f32 {
        16.0
    }

    // ── 组件尺寸 ──
    pub fn progress_bar_height(&self) -> f32 {
        8.0
    } // 进度条高度
    pub fn panel_title_height(&self) -> f32 {
        self.size_panel_header_row_h()
    } // 面板标题栏高度
    /// 旧底栏高度；新布局已去除常驻状态栏，布局计算传 `0`。
    pub fn status_bar_height(&self) -> f32 {
        0.0
    }
    /// 左侧 Activity Rail 宽度(全平台统一)。
    pub fn activity_rail_width(&self) -> f32 {
        56.0
    }
    /// Rail 完全隐藏时的左缘恢复条宽度(可点开回)。
    pub fn activity_rail_collapsed_strip_width(&self) -> f32 {
        8.0
    }
    /// Activity Rail 图标按钮边长。
    pub fn size_activity_rail_btn(&self) -> f32 {
        40.0
    }
    /// Activity Rail 内图标绘制边长(略大于通用 glyph，便于辨认)。
    pub fn size_activity_rail_icon(&self) -> f32 {
        22.0
    }
    /// Toast 正文最大换行宽度。
    pub fn toast_max_text_width(&self) -> f32 {
        340.0
    }
    /// Toast 距屏边外边距。
    pub fn toast_screen_margin(&self) -> f32 {
        16.0
    }
    /// Toast 最小宽度。
    pub fn toast_min_width(&self) -> f32 {
        240.0
    }
    /// Toast 操作行按钮高度。
    pub fn toast_action_btn_h(&self) -> f32 {
        24.0
    }
    /// Toast 标题与正文间距。
    pub fn toast_title_body_gap(&self) -> f32 {
        4.0
    }
    /// 按级别着色的 Toast 底(标题+正文布局用，一眼区分严重度)。
    pub fn toast_fill(&self, accent: Color32) -> Color32 {
        let base = if self.is_light_theme() {
            self.color_panel_surface()
        } else {
            self.chrome_bar_fill()
        };
        let t = if self.is_light_theme() { 0.14 } else { 0.28 };
        Self::lerp_rgb(base, accent, t)
    }
    /// Toast 描边：同色系略深/略亮。
    pub fn toast_stroke_color(&self, accent: Color32) -> Color32 {
        let t = if self.is_light_theme() { 0.55 } else { 0.45 };
        Self::lerp_rgb(accent, self.chrome_bar_fill(), 1.0 - t)
    }
    /// Toast 标题字色(跟级别走)。
    pub fn toast_title_color(&self, accent: Color32) -> Color32 {
        if self.is_light_theme() {
            Self::lerp_rgb(accent, Color32::BLACK, 0.35)
        } else {
            Self::lerp_rgb(accent, Color32::WHITE, 0.35)
        }
    }
    fn lerp_rgb(a: Color32, b: Color32, t: f32) -> Color32 {
        let t = t.clamp(0.0, 1.0);
        let lerp = |x: u8, y: u8| ((x as f32) * (1.0 - t) + (y as f32) * t).round() as u8;
        Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
    }

    fn nudge_rgb(color: Color32, delta: i16) -> Color32 {
        let adj = |v: u8| (i16::from(v) + delta).clamp(0, 255) as u8;
        Color32::from_rgb(adj(color.r()), adj(color.g()), adj(color.b()))
    }

    /// 顶栏 / 左边图标栏相对终端底的最小表面对比（一眼可分，又不是换一套色板）。
    const CHROME_TERMINAL_MIN_CONTRAST: f32 = 1.22;
    /// 左右分栏两栏之间的最小表面对比。
    const SPLIT_PANE_MIN_CONTRAST: f32 = 1.10;
    /// 表面提亮 / 压暗的最大 RGB 步长，避免跨度过大。
    const SURFACE_LIFT_MAX_DELTA: i16 = 24;

    fn relative_luminance(color: Color32) -> f32 {
        fn chan(c: u8) -> f32 {
            let x = f32::from(c) / 255.0;
            if x <= 0.03928 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * chan(color.r()) + 0.7152 * chan(color.g()) + 0.0722 * chan(color.b())
    }

    fn surface_contrast_ratio(a: Color32, b: Color32) -> f32 {
        let l_a = Self::relative_luminance(a);
        let l_b = Self::relative_luminance(b);
        let (hi, lo) = if l_a > l_b { (l_a, l_b) } else { (l_b, l_a) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// 把 `fill` 沿远离 `against` 的方向微调，直到表面对比达到 `min_ratio`，或达到 `max_delta`。
    fn lift_surface_from(fill: Color32, against: Color32, min_ratio: f32, max_delta: i16) -> Color32 {
        if Self::surface_contrast_ratio(fill, against) >= min_ratio {
            return fill;
        }
        let fill_l = Self::relative_luminance(fill);
        let against_l = Self::relative_luminance(against);
        let step: i16 = if (fill_l - against_l).abs() < 1e-6 {
            if against_l < 0.5 { 1 } else { -1 }
        } else if fill_l > against_l {
            1
        } else {
            -1
        };
        let mut c = fill;
        for _ in 0..max_delta {
            if Self::surface_contrast_ratio(c, against) >= min_ratio {
                return c;
            }
            let next = Self::nudge_rgb(c, step);
            if next == c {
                break;
            }
            c = next;
        }
        c
    }
    /// 顶栏菜单行(终端 / 编辑 / 视图 / 工具 / 帮助)
    pub fn menu_bar_height(&self) -> f32 {
        32.0
    }
    /// 顶栏 / 底栏内容区可用高度(Panel 高度减去垂直 margin)
    pub fn chrome_bar_content_height(&self, bar_height: f32) -> f32 {
        (bar_height - self.margin_chrome_bar().sum().y).max(20.0)
    }
    pub fn title_bar_height(&self) -> f32 {
        36.0
    }
    pub fn top_chrome_total_height(&self) -> f32 {
        self.menu_bar_height()
    }

    // ── 常用 alpha 颜色辅助方法 ──
    /// 暗夜：在表面上的前景 alpha(白字)；浅色/彩色：沿用 `fg_high` 的 RGB。
    pub fn fg_high_alpha(&self, alpha: u8) -> Color32 {
        if self.is_light_theme() || self.uses_solid_fg_palette() {
            let c = self.fg_high.to_color32();
            let [r, g, b, _] = c.to_array();
            Color32::from_rgba_unmultiplied(r, g, b, alpha)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, alpha)
        }
    }
    pub fn fg_high_a10(&self) -> Color32 {
        self.fg_high_alpha(10)
    } // 状态栏底 / 按钮 idle
    pub fn fg_high_a20_tool(&self) -> Color32 {
        self.fg_high_alpha(20)
    } // 工具按钮默认 ≈8%
    pub fn fg_high_a31(&self) -> Color32 {
        self.fg_high_alpha(31)
    } // 占位 / 12% 字
    pub fn fg_high_a64_tool_hover(&self) -> Color32 {
        self.fg_high_alpha(64)
    } // 工具按钮 hover ≈25%
    pub fn fg_high_a15(&self) -> Color32 {
        self.fg_high_alpha(15)
    } // 极淡边框
    pub fn fg_high_a20(&self) -> Color32 {
        self.fg_high_alpha(20)
    } // subtle_line
    pub fn fg_high_a46(&self) -> Color32 {
        self.fg_high_alpha(46)
    } // 次选文字
    pub fn fg_high_a51(&self) -> Color32 {
        self.fg_high_alpha(51)
    } // panel title
    pub fn fg_high_a64(&self) -> Color32 {
        self.fg_high_alpha(64)
    } // LOW 约 0.25
    pub fn fg_high_a76(&self) -> Color32 {
        self.fg_high_alpha(76)
    } // 标签文字 0.3
    pub fn fg_high_a100(&self) -> Color32 {
        self.fg_high_alpha(100)
    } // placeholder
    pub fn fg_high_a128(&self) -> Color32 {
        self.fg_high_alpha(128)
    } // subtle_label
    pub fn fg_high_a179(&self) -> Color32 {
        self.fg_high_alpha(179)
    } // 约 0.7 普通文字
    pub fn fg_high_a200(&self) -> Color32 {
        self.fg_high_alpha(200)
    } // 选中文字
    pub fn fg_high_a230(&self) -> Color32 {
        self.fg_high_alpha(230)
    } // MEDIUM 约 0.9

    /// ACCENT alpha 版本
    pub fn accent_alpha(&self, alpha: u8) -> Color32 {
        let c = self.accent.to_color32();
        let [r, g, b, _] = c.to_array();
        Color32::from_rgba_unmultiplied(r, g, b, alpha)
    }
    pub fn accent_a10(&self) -> Color32 {
        self.accent_alpha(10)
    } // 按钮 hover 背景
    pub fn accent_a13(&self) -> Color32 {
        self.accent_alpha(13)
    } // bg_selected
    pub fn accent_a89(&self) -> Color32 {
        self.accent_alpha(89)
    } // accent_dim
    pub fn accent_a128(&self) -> Color32 {
        self.accent_alpha(128)
    } // 中等高亮
    pub fn accent_a200(&self) -> Color32 {
        self.accent_alpha(200)
    } // 强选中

    /// GREEN alpha 版本
    pub fn green_alpha(&self, alpha: u8) -> Color32 {
        let c = self.green.to_color32();
        let [r, g, b, _] = c.to_array();
        Color32::from_rgba_unmultiplied(r, g, b, alpha)
    }
    pub fn green_a64(&self) -> Color32 {
        self.green_alpha(64)
    } // green_dim
    pub fn green_a200(&self) -> Color32 {
        self.green_alpha(200)
    } // 强绿色

    /// RED alpha 版本
    pub fn red_alpha(&self, alpha: u8) -> Color32 {
        let c = self.red.to_color32();
        let [r, g, b, _] = c.to_array();
        Color32::from_rgba_unmultiplied(r, g, b, alpha)
    }
    pub fn red_a128(&self) -> Color32 {
        self.red_alpha(128)
    } // 半透明红色

    /// 图表网格线等极淡分隔(随前景色变化，适配明暗主题)
    pub fn subtle_line_color(&self) -> Color32 {
        self.fg_high_alpha(20)
    }

    /// 图表坐标刻度等次要标注
    pub fn subtle_label_color(&self) -> Color32 {
        self.fg_high_alpha(60)
    }

    /// 侧栏/会话列表等：行悬停底色 rgba(255,255,255,0.03)
    pub fn list_row_hover_bg(&self) -> Color32 {
        self.bg_hover_color()
    }

    /// 侧栏/会话列表等：行选中底色 rgba(102,126,234,0.05)
    pub fn list_row_selected_bg(&self) -> Color32 {
        self.bg_selected_color()
    }

    /// 列表行选中底（侧栏、命令历史、菜单当前项、下拉）。
    /// 暗夜用实色，只比面板略亮。查找命中和文字拖选不走这里。
    ///
    /// 55 是选中行的灰阶，不是 `bg_window` 的 (37, 37, 37)。
    pub fn color_list_row_selected_fill(&self) -> Color32 {
        const NIGHT_LIST_ROW_SELECTED: u8 = 55;
        if self.uses_modern_palette() {
            Color32::from_rgb(
                NIGHT_LIST_ROW_SELECTED,
                NIGHT_LIST_ROW_SELECTED,
                NIGHT_LIST_ROW_SELECTED,
            )
        } else {
            self.list_row_selected_bg()
        }
    }
}

#[cfg(test)]
mod theme_semantic_tests {
    use super::Theme;

    fn all_builtin_themes() -> [Theme; 4] {
        [
            Theme::dark(),
            Theme::light(),
            Theme::ocean(),
            Theme::forest(),
        ]
    }

    fn contrast_ratio(fg: egui::Color32, bg: egui::Color32) -> f32 {
        fn chan(c: u8) -> f32 {
            let x = f32::from(c) / 255.0;
            if x <= 0.03928 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        }
        let l_fg = 0.2126 * chan(fg.r()) + 0.7152 * chan(fg.g()) + 0.0722 * chan(fg.b());
        let l_bg = 0.2126 * chan(bg.r()) + 0.7152 * chan(bg.g()) + 0.0722 * chan(bg.b());
        let (hi, lo) = if l_fg > l_bg {
            (l_fg, l_bg)
        } else {
            (l_bg, l_fg)
        };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn hairline_width_one_physical_pixel() {
        use egui::Context;
        let ctx = Context::default();
        let ppp = ctx.pixels_per_point();
        let w = Theme::dark().hairline_width(&ctx);
        assert!(
            (w * ppp - 1.0).abs() < 0.01,
            "hairline * ppp = {} (ppp={ppp})",
            w * ppp
        );
    }

    #[test]
    fn all_builtin_themes_form_hint_readable() {
        for theme in all_builtin_themes() {
            let hint = theme.color_form_hint();
            let fill = theme.color_text_input_fill();
            assert!(
                contrast_ratio(hint, fill) >= 2.8,
                "{}: hint vs input fill contrast {:.2}",
                theme.name,
                contrast_ratio(hint, fill)
            );
        }
    }

    #[test]
    fn all_builtin_themes_input_text_brighter_than_hint() {
        for theme in all_builtin_themes() {
            let input = theme.color_text_input_text();
            let hint = theme.color_form_hint();
            let fill = theme.color_text_input_fill();
            let input_cr = contrast_ratio(input, fill);
            let hint_cr = contrast_ratio(hint, fill);
            assert!(
                input_cr > hint_cr,
                "{}: input contrast {:.2} should exceed hint {:.2}",
                theme.name,
                input_cr,
                hint_cr
            );
            assert!(
                input_cr >= 4.5,
                "{}: input text vs fill contrast {:.2}",
                theme.name,
                input_cr
            );
        }
    }

    #[test]
    fn solid_palette_classification() {
        assert!(Theme::dark().uses_solid_fg_palette());
        assert!(Theme::dark().uses_modern_palette());
        assert!(Theme::light().uses_solid_fg_palette());
        assert!(Theme::ocean().uses_solid_fg_palette());
        assert!(Theme::forest().uses_solid_fg_palette());
    }

    #[test]
    fn modal_primary_text_contrast_on_accent() {
        for theme in all_builtin_themes() {
            let text = theme.color_modal_primary_text();
            let fill = theme.color_modal_primary_fill();
            let min_cr = if theme.uses_modern_palette() {
                2.8
            } else {
                3.0
            };
            assert!(
                contrast_ratio(text, fill) >= min_cr,
                "{}: primary button contrast {:.2}",
                theme.name,
                contrast_ratio(text, fill)
            );
        }
    }

    #[test]
    fn all_builtin_themes_caption_and_icon_readable() {
        for theme in all_builtin_themes() {
            let bg = theme.bg_window_color();
            assert!(
                contrast_ratio(theme.color_caption_text(), bg) >= 2.5,
                "{}: caption on panel {:.2}",
                theme.name,
                contrast_ratio(theme.color_caption_text(), bg)
            );
            assert!(
                contrast_ratio(theme.color_sidebar_header_icon(), bg) >= 2.5,
                "{}: close icon idle {:.2}",
                theme.name,
                contrast_ratio(theme.color_sidebar_header_icon(), bg)
            );
            assert!(
                contrast_ratio(theme.color_tab_offline_dot(), theme.bg_tab_bar_color()) >= 2.0,
                "{}: tab offline dot {:.2}",
                theme.name,
                contrast_ratio(theme.color_tab_offline_dot(), theme.bg_tab_bar_color())
            );
        }
    }

    #[test]
    fn all_builtin_themes_panel_stroke_nonzero() {
        for theme in all_builtin_themes() {
            assert!(
                theme.panel_stroke_color().a() > 0,
                "{}: panel stroke alpha",
                theme.name
            );
            assert!(
                theme.divider_stroke_color().a() > 0,
                "{}: divider stroke alpha",
                theme.name
            );
            // 暗夜等现代主题 stroke_width=0，外框色仅作 token 保留，不测可见对比度
            if theme.stroke_width_panel() > 0.0 {
                let bg = theme.surface_panel();
                // 森林实色主题实测 1.12，本断言只守护「描边与面板底色不是同色」的下限。
                assert!(
                    contrast_ratio(theme.panel_stroke_color(), bg) >= 1.10,
                    "{}: panel border vs panel bg {:.2}",
                    theme.name,
                    contrast_ratio(theme.panel_stroke_color(), bg)
                );
            }
        }
    }

    #[test]
    fn modal_stroke_separates_stacked_dialogs() {
        fn composite_over(fg: egui::Color32, bg: egui::Color32) -> egui::Color32 {
            // `Color32` 存的是预乘 alpha，不能再乘一次。
            let a = f32::from(fg.a()) / 255.0;
            let mix = |f: u8, b: u8| (f32::from(f) + f32::from(b) * (1.0 - a)).round() as u8;
            egui::Color32::from_rgb(
                mix(fg.r(), bg.r()),
                mix(fg.g(), bg.g()),
                mix(fg.b(), bg.b()),
            )
        }

        let ctx = egui::Context::default();
        // `set_pixels_per_point` 要下一帧才生效；先设置再用一帧把缩放钉住。
        ctx.set_pixels_per_point(2.0);
        ctx.run_pass(egui::RawInput::default(), |_| {}).textures_delta.clear();
        assert!(
            (ctx.pixels_per_point() - 2.0).abs() < 0.01,
            "test context ppp {}",
            ctx.pixels_per_point()
        );
        for theme in all_builtin_themes() {
            let stroke = theme.modal_stroke(&ctx);
            let frame = theme.frame_modal_window(&ctx);
            let hairline = theme.hairline_width(&ctx);
            assert!(
                (stroke.width - hairline).abs() < 0.01 && stroke.width < 1.0,
                "{}: modal stroke width {} should be one physical pixel at 2×, not a logical 1px",
                theme.name,
                stroke.width
            );
            assert_eq!(frame.stroke, stroke);
            assert_eq!(frame.fill, theme.color_panel_surface());
            let bg = theme.color_panel_surface();
            let painted = composite_over(stroke.color, bg);
            let ratio = contrast_ratio(painted, bg);
            assert!(
                ratio >= 1.25,
                "{}: modal stroke vs panel {:.2}",
                theme.name,
                ratio
            );
            if theme.stroke_width_panel() > 0.0 {
                assert_eq!(stroke.color, theme.panel_stroke().color);
                assert_eq!(frame.inner_margin, egui::Margin::ZERO);
            } else {
                assert_eq!(frame.inner_margin, egui::Margin::same((stroke.width) as i8));
                assert_eq!(theme.frame_region_panel().stroke.width, 0.0);
            }
        }

        let dark = Theme::dark();
        assert!(dark.uses_modern_palette());
        assert_eq!(dark.stroke_width_panel(), 0.0);
        assert_eq!(dark.color_modal_stroke(), dark.fg_high_alpha(40));
        assert!(dark.color_modal_stroke().a() <= 40);
        let painted = composite_over(dark.color_modal_stroke(), dark.color_panel_surface());
        assert!(
            contrast_ratio(painted, dark.color_panel_surface()) >= 1.6,
            "暗夜 modal stroke should read on the same panel fill"
        );
        assert_ne!(
            dark.color_modal_header_divider(),
            dark.border_divider_color(),
            "modal header divider should be a soft fg hairline, not solid #2d2d2d"
        );
        assert_eq!(
            dark.color_modal_header_divider(),
            dark.color_panel_header_divider()
        );
    }

    #[test]
    fn all_builtin_themes_text_tiers_readable_on_chrome() {
        for theme in all_builtin_themes() {
            for (name, bg) in [
                ("panel", theme.surface_panel()),
                ("tab_bar", theme.surface_elevated()),
                ("chrome", theme.chrome_bar_fill()),
                ("split_nav", theme.color_split_nav_fill()),
                ("split_detail", theme.color_split_detail_fill()),
            ] {
                assert!(
                    contrast_ratio(theme.text_primary(), bg) >= 4.5,
                    "{} {}: primary {:.2}",
                    theme.name,
                    name,
                    contrast_ratio(theme.text_primary(), bg)
                );
                let sec_min = if theme.is_light_theme() { 3.5 } else { 2.8 };
                let ter_min = if theme.is_light_theme() { 3.0 } else { 2.2 };
                assert!(
                    contrast_ratio(theme.text_secondary(), bg) >= sec_min,
                    "{} {}: secondary {:.2}",
                    theme.name,
                    name,
                    contrast_ratio(theme.text_secondary(), bg)
                );
                assert!(
                    contrast_ratio(theme.text_tertiary(), bg) >= ter_min,
                    "{} {}: tertiary {:.2}",
                    theme.name,
                    name,
                    contrast_ratio(theme.text_tertiary(), bg)
                );
                assert!(
                    contrast_ratio(theme.color_caption_text(), bg) >= sec_min,
                    "{} {}: caption {:.2}",
                    theme.name,
                    name,
                    contrast_ratio(theme.color_caption_text(), bg)
                );
            }
        }
    }

    #[test]
    fn all_builtin_themes_body_text_contrast() {
        for theme in all_builtin_themes() {
            let bg = theme.surface_panel();
            assert!(
                contrast_ratio(theme.text_primary(), bg) >= 4.5,
                "{}: primary text on panel {:.2}",
                theme.name,
                contrast_ratio(theme.text_primary(), bg)
            );
        }
    }

    #[test]
    fn all_builtin_themes_primary_hover_brighter_than_idle() {
        for theme in all_builtin_themes() {
            let idle = theme.color_modal_primary_fill();
            let hover = theme.color_modal_primary_fill_hover();
            let idle_lum = f32::from(idle.r()) + f32::from(idle.g()) + f32::from(idle.b());
            let hover_lum = f32::from(hover.r()) + f32::from(hover.g()) + f32::from(hover.b());
            assert!(
                hover_lum > idle_lum,
                "{}: hover fill should be brighter than idle",
                theme.name
            );
        }
    }

    #[test]
    fn all_builtin_themes_ops_and_alert_surfaces_readable() {
        for theme in all_builtin_themes() {
            let card = theme.color_ops_card_fill();
            let canvas = theme.color_ops_canvas();
            let console = theme.color_ops_console_fill();
            let alert = theme.color_alert_box_fill();
            let min_body = 4.5;
            let min_meta = 3.0;
            for (label, fg, bg, min) in [
                ("primary/canvas", theme.text_primary(), canvas, min_body),
                ("primary/card", theme.text_primary(), card, min_body),
                ("secondary/card", theme.text_secondary(), card, min_meta),
                (
                    "danger/card",
                    theme.color_status_negative_text(),
                    card,
                    min_meta,
                ),
                (
                    "positive/card",
                    theme.color_status_positive_text(),
                    card,
                    min_meta,
                ),
                (
                    "filter/card",
                    theme.color_ops_filter_accent(),
                    card,
                    min_meta,
                ),
                (
                    "danger/panel",
                    theme.color_danger_emphasis(),
                    theme.surface_panel(),
                    min_meta,
                ),
                (
                    "warning/panel",
                    theme.color_status_warning_text(),
                    theme.surface_panel(),
                    min_meta,
                ),
                (
                    "console cmd",
                    theme.color_ops_console_cmd(),
                    console,
                    min_meta,
                ),
                (
                    "console err",
                    theme.color_ops_console_error(),
                    console,
                    min_meta,
                ),
                (
                    "console text",
                    theme.color_ops_console_text(),
                    console,
                    min_meta,
                ),
                ("primary/console", theme.text_primary(), console, min_body),
                ("alert body", theme.text_primary(), alert, min_body),
                (
                    "alert title",
                    theme.color_status_negative_text(),
                    alert,
                    min_meta,
                ),
            ] {
                let ratio = contrast_ratio(fg, bg);
                assert!(
                    ratio >= min,
                    "{} {}: contrast {:.2} < {min}",
                    theme.name,
                    label,
                    ratio
                );
            }
            let warn = theme.amber_color();
            let warn_fill = theme.toast_fill(warn);
            let warn_title = theme.toast_title_color(warn);
            let warn_cr = contrast_ratio(warn_title, warn_fill);
            assert!(
                warn_cr >= min_meta,
                "{}: warning title contrast {:.2}",
                theme.name,
                warn_cr
            );
        }
    }

    #[test]
    fn progress_tokens_readable_without_reusing_text_selection() {
        for theme in all_builtin_themes() {
            let fill = theme.color_progress_fill();
            let track = theme.color_progress_track();
            let label = theme.color_progress_label();
            let selection = theme.color_text_selection_bg();
            assert_ne!(
                fill, selection,
                "{}: progress fill must not be the text-selection color",
                theme.name
            );
            assert!(
                selection.a() < 250,
                "{}: text selection stays translucent (alpha {})",
                theme.name,
                selection.a()
            );
            assert_eq!(fill.a(), 255, "{}: progress fill is opaque", theme.name);
            assert_eq!(track.a(), 255, "{}: progress track is opaque", theme.name);
            let label_cr = contrast_ratio(label, fill);
            assert!(
                label_cr >= 4.5,
                "{}: progress label vs fill {:.2}",
                theme.name,
                label_cr
            );
            let fill_cr = contrast_ratio(fill, track);
            assert!(
                fill_cr >= 1.5,
                "{}: progress fill vs track {:.2}",
                theme.name,
                fill_cr
            );
            let track_cr = contrast_ratio(track, theme.color_panel_surface());
            assert!(
                track_cr >= 1.25,
                "{}: progress track vs panel {:.2}",
                theme.name,
                track_cr
            );
        }
        assert_eq!(
            Theme::dark().color_text_selection_bg(),
            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 72)
        );
    }

    #[test]
    fn sftp_file_tones_contrast_and_differ_by_preset() {
        use super::SftpFileTone;

        let tones = [
            SftpFileTone::Dir,
            SftpFileTone::Hidden,
            SftpFileTone::Code,
            SftpFileTone::Shell,
            SftpFileTone::Data,
            SftpFileTone::Config,
            SftpFileTone::Doc,
            SftpFileTone::Plain,
        ];
        for theme in all_builtin_themes() {
            let bg = theme.color_panel_surface();
            for tone in tones {
                let fg = theme.color_sftp_file_name(tone);
                let min = if tone == SftpFileTone::Hidden {
                    3.0
                } else {
                    4.5
                };
                let name_cr = contrast_ratio(fg, bg);
                assert!(
                    name_cr >= min,
                    "{} {:?}: file name contrast {:.2} < {min}",
                    theme.name,
                    tone,
                    name_cr
                );
                let (badge_fill, ink) = theme.color_sftp_badge(tone);
                let badge_cr = contrast_ratio(ink, badge_fill);
                // 暗夜普通文件色块沿用 flux 的 slate，实测约 4.1:1，不低于 4.0。
                assert!(
                    badge_cr >= 4.0,
                    "{} {:?}: badge ink contrast {:.2}",
                    theme.name,
                    tone,
                    badge_cr
                );
            }
            let meta_cr = contrast_ratio(theme.color_sftp_meta_text(), bg);
            assert!(meta_cr >= 3.0, "{}: sftp meta {:.2}", theme.name, meta_cr);
        }

        let code = SftpFileTone::Code;
        let dark = Theme::dark().color_sftp_file_name(code);
        let light = Theme::light().color_sftp_file_name(code);
        let ocean = Theme::ocean().color_sftp_file_name(code);
        let forest = Theme::forest().color_sftp_file_name(code);
        assert_ne!(dark, light);
        assert_ne!(dark, ocean);
        assert_ne!(dark, forest);
        assert_ne!(ocean, forest);
        assert_ne!(light, ocean);

        // 暗夜文件名色保持原 flux 色板，避免折进主题时改观感。
        assert_eq!(dark, egui::Color32::from_rgb(0xbf, 0xdb, 0xfe));
        assert_eq!(
            Theme::dark().color_sftp_file_name(SftpFileTone::Shell),
            egui::Color32::from_rgb(0xa7, 0xf3, 0xd0)
        );
        assert_eq!(
            Theme::dark().color_sftp_file_name(SftpFileTone::Data),
            egui::Color32::from_rgb(0xfd, 0xe6, 0x8a)
        );
        assert_eq!(
            Theme::dark().color_sftp_file_name(SftpFileTone::Config),
            egui::Color32::from_rgb(0xdd, 0xd6, 0xfe)
        );
        assert_eq!(
            Theme::dark().color_sftp_badge(SftpFileTone::Code),
            (
                egui::Color32::from_rgb(0x60, 0xa5, 0xfa),
                egui::Color32::from_rgb(0x0b, 0x12, 0x20),
            )
        );
        assert_eq!(
            Theme::light().color_sftp_file_name(SftpFileTone::Code),
            egui::Color32::from_rgb(30, 64, 175)
        );
    }

    #[test]
    fn all_builtin_themes_chrome_contrasts_with_terminal() {
        for theme in all_builtin_themes() {
            let chrome = theme.chrome_bar_fill();
            let terminal = theme.surface_terminal();
            let cr = Theme::surface_contrast_ratio(chrome, terminal);
            assert!(
                cr >= Theme::CHROME_TERMINAL_MIN_CONTRAST,
                "{}: chrome {:?} vs terminal {:?} contrast {:.3}",
                theme.name,
                chrome,
                terminal,
                cr
            );
            // 菜单行与标签栏必须同色。
            assert_eq!(theme.frame_top_chrome().fill, chrome);
            assert_eq!(theme.frame_chrome_bar().fill, chrome);
            // 终端背景保持预设值，不被顶栏提亮连带改掉。
            assert_eq!(terminal, theme.bg_terminal_color());
        }
        assert_eq!(
            Theme::dark().bg_terminal_color(),
            egui::Color32::from_rgb(18, 18, 18)
        );
        assert_eq!(
            Theme::light().bg_terminal_color(),
            egui::Color32::from_rgb(255, 255, 255)
        );
        assert_eq!(
            Theme::ocean().bg_terminal_color(),
            egui::Color32::from_rgb(30, 48, 66)
        );
        assert_eq!(
            Theme::forest().bg_terminal_color(),
            egui::Color32::from_rgb(26, 42, 35)
        );
    }

    #[test]
    fn forest_chrome_already_distinct_stays_on_tab_bar_token() {
        let theme = Theme::forest();
        assert_eq!(theme.chrome_bar_fill(), theme.bg_tab_bar_color());
    }

    #[test]
    fn all_builtin_themes_split_panes_differ() {
        for theme in all_builtin_themes() {
            let nav = theme.color_split_nav_fill();
            let detail = theme.color_split_detail_fill();
            let cr = Theme::surface_contrast_ratio(nav, detail);
            assert_ne!(nav, detail, "{}: split nav and detail must differ", theme.name);
            assert!(
                cr >= Theme::SPLIT_PANE_MIN_CONTRAST,
                "{}: split nav {:?} vs detail {:?} contrast {:.3}",
                theme.name,
                nav,
                detail,
                cr
            );
            // 右栏沿用面板底，不改连接列表 / 右 dock 表面。
            assert_eq!(detail, theme.surface_panel());
            assert_eq!(detail, theme.color_panel_surface());
            assert_eq!(theme.size_split_pane_divider_w(), 1.0);
            let div = theme.color_split_pane_divider();
            assert!(
                Theme::surface_contrast_ratio(div, detail) >= 1.15
                    || div.a() >= 36,
                "{}: split divider {:?} too weak on {:?}",
                theme.name,
                div,
                detail
            );
        }
    }

    #[test]
    fn lift_surface_from_is_noop_when_already_distinct() {
        let fill = egui::Color32::from_rgb(40, 60, 50);
        let against = egui::Color32::from_rgb(26, 42, 35);
        assert!(Theme::surface_contrast_ratio(fill, against) >= Theme::CHROME_TERMINAL_MIN_CONTRAST);
        assert_eq!(
            Theme::lift_surface_from(fill, against, Theme::CHROME_TERMINAL_MIN_CONTRAST, 24),
            fill
        );
    }

    #[test]
    fn dark_tab_bar_token_must_use_chrome_not_header_band() {
        let theme = Theme::dark();
        // 回归：Linux 标签栏若误用 color_panel_header_band_fill，空区会停在旧 bg_tab_bar #141414。
        assert_eq!(theme.color_panel_header_band_fill(), theme.bg_tab_bar_color());
        assert_eq!(theme.color_panel_header_band_fill(), theme.surface_elevated());
        assert_ne!(theme.chrome_bar_fill(), theme.color_panel_header_band_fill());
        assert_eq!(theme.chrome_bar_fill(), egui::Color32::from_rgb(37, 37, 37));
        assert_eq!(theme.bg_tab_bar_color(), egui::Color32::from_rgb(20, 20, 20));
        assert_eq!(theme.bg_terminal_color(), egui::Color32::from_rgb(18, 18, 18));
        let div = theme.color_tab_bar_divider();
        assert_eq!(div.a(), 255, "tab/terminal divider must be opaque, got {div:?}");
        assert_ne!(div, theme.surface_terminal());
        assert_ne!(div, theme.chrome_bar_fill());
        assert!(
            Theme::surface_contrast_ratio(div, theme.surface_terminal())
                >= Theme::CHROME_TERMINAL_MIN_CONTRAST,
            "divider {:?} vs terminal contrast {:.3}",
            div,
            Theme::surface_contrast_ratio(div, theme.surface_terminal())
        );
    }
}
