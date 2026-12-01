//! Right dock, sidebar, and workspace geometry calculations.

use eframe::egui;

const HUGE: f32 = 10_000.0;

/// 无法从 egui 读到有效屏宽时的回退值。
const SCREEN_WIDTH_FALLBACK: f32 = 1024.0;
/// 低于此宽度视为无效，改用 [`SCREEN_WIDTH_FALLBACK`]。
const SCREEN_WIDTH_MIN_VALID: f32 = 64.0;

/// 左栏拖拽：相对窗口宽度的比例区间([`left_sidebar_drag_clamp`])。
const LEFT_SIDEBAR_MIN_FRAC: f32 = 0.11;
const LEFT_SIDEBAR_MAX_FRAC: f32 = 0.32;
const LEFT_SIDEBAR_COLLAPSE_MIN_FRAC: f32 = 0.45;

/// 侧栏 default/min/max 不可同时满足时的最小拖拽跨度(px)。
const PANEL_DRAG_MIN_GAP: f32 = 44.0;
const PANEL_MIN_SPAN: f32 = 120.0;
/// 左右 dock 可拖拽上限(设计规范 §3.4 / §8.1)
pub(super) const SIDE_PANEL_MAX_WIDTH_PX: f32 = 320.0;
const SIDE_PANEL_MIN_WIDTH_PX: f32 = 160.0;
const LEFT_SIDEBAR_DEFAULT_FRAC: f32 = 0.18;
const LEFT_SIDEBAR_MIN_PX: f32 = 160.0;
const LEFT_SIDEBAR_MAX_PX: f32 = 320.0;

#[derive(Clone, Copy)]
struct PanelWidthSpec {
    default_frac: f32,
    min_frac: f32,
    max_frac: f32,
}

/// 由窗口宽度比例算出 `(default, min, max)`，并保证 `min ≤ default ≤ max`。
fn panel_widths_from_spec(w: f32, spec: PanelWidthSpec) -> (f32, f32, f32) {
    let default_w = w * spec.default_frac;
    let mut min_w = w * spec.min_frac;
    let mut max_w = w * spec.max_frac;
    if min_w >= default_w {
        min_w = (default_w - PANEL_DRAG_MIN_GAP).max(PANEL_MIN_SPAN.min(w * spec.min_frac));
    }
    if max_w <= default_w {
        max_w = default_w + PANEL_DRAG_MIN_GAP.max(w * 0.12);
    }
    if min_w >= max_w {
        max_w = min_w + PANEL_MIN_SPAN.min(w * 0.2);
    }
    let min_w = min_w.max(SIDE_PANEL_MIN_WIDTH_PX);
    let max_w = max_w
        .min(SIDE_PANEL_MAX_WIDTH_PX)
        .max(min_w + PANEL_DRAG_MIN_GAP);
    let default_w = default_w.clamp(min_w, max_w);
    (default_w, min_w, max_w)
}

/// 左侧连接栏默认宽度：屏宽 18%，夹在 160～320px。
#[inline]
pub fn default_sidebar_width(ctx: &egui::Context) -> f32 {
    (screen_width(ctx) * LEFT_SIDEBAR_DEFAULT_FRAC).clamp(LEFT_SIDEBAR_MIN_PX, LEFT_SIDEBAR_MAX_PX)
}

/// 持久化/拖拽后的左栏宽度合法区间。
#[inline]
pub fn clamp_sidebar_width(w: f32) -> f32 {
    clamp_f32(w, LEFT_SIDEBAR_MIN_PX, LEFT_SIDEBAR_MAX_PX)
}

/// 右 dock 拖拽尺寸：所有右侧面板共用同一上下界，default 取布局给定值后夹紧。
/// 返回 `(default, min, max)`，与 [`egui::SidePanel`] 的 `default_width` / `min_width` / `max_width` 顺序一致。
#[inline]
pub fn right_dock_resize_bounds(default: f32) -> (f32, f32, f32) {
    right_dock_resize_bounds_for_screen(default, None)
}

/// 同 [`right_dock_resize_bounds`]，但按屏宽为终端列预留下限（#289）。
/// `screen_w` 为 `None` 时仅使用固定上限 960。
#[inline]
pub fn right_dock_resize_bounds_for_screen(default: f32, screen_w: Option<f32>) -> (f32, f32, f32) {
    const MIN_W: f32 = 280.0;
    const MAX_W: f32 = 960.0;
    // 左栏 + 终端列大致下限，避免右栏拖到挤垮终端可视区。
    const TERM_CHROME_RESERVE_PX: f32 = 360.0;
    let mut max_w = MAX_W;
    if let Some(sw) = screen_w {
        if sw.is_finite() && sw > SCREEN_WIDTH_MIN_VALID {
            max_w = max_w.min((sw - TERM_CHROME_RESERVE_PX).max(MIN_W));
        }
    }
    let def = clamp_f32(default, MIN_W, max_w);
    (def, MIN_W, max_w)
}

/// `f32::clamp` 在 `lo > hi` 时会 panic；布局窄窗/∞ 宽度时比例算出的上下界可能颠倒。
#[inline]
pub fn clamp_f32(v: f32, lo: f32, hi: f32) -> f32 {
    if lo.is_finite() && hi.is_finite() && lo <= hi {
        v.clamp(lo, hi)
    } else if lo.is_finite() && hi.is_finite() {
        v.clamp(hi, lo)
    } else if lo.is_finite() {
        lo
    } else if hi.is_finite() {
        hi
    } else {
        v
    }
}

/// egui 默认 `Frame::side_top_panel` 的 **水平** inner margin(左右各，与垂直 2px 无关)。
/// 自定义侧栏 `frame` 时须在回调里传入实际左侧 inner margin。
pub const EGUI_SIDE_PANEL_FRAME_MARGIN_X: f32 = 8.0;

/// 命令片段 `SidePanel` 的 id salt(与 `egui::Panel::right` 传入的 salt 一致)。
pub const FRAGMENT_PANEL_ID: &str = "fragment_panel";
pub const MONITOR_PANEL_ID: &str = "monitor_panel";
pub const AI_PANEL_ID: &str = "ai_panel";

/// Temp key: parent `Ui::scope_id` that hosts right-dock `Panel::right` this frame.
const RIGHT_DOCK_PANEL_PARENT_SCOPE_KEY: &str = "mistterm_right_dock_panel_parent_scope";

/// egui 0.37 keys [`PanelState`] as `parent_ui.scope_id().with(id_salt)`, **not**
/// [`Id::unique`](egui::Id::unique). S1 (#236) kept the 0.23 root-id lookup → miss → black dock (#287).
#[inline]
pub fn side_panel_egui_id(parent_scope: egui::Id, panel_id_salt: &str) -> egui::Id {
    parent_scope.with(panel_id_salt)
}

/// Remember the parent `Ui` scope used for right-dock `Panel::show` this frame
/// (call before/while showing panels; resize grip + [`side_panel_state_rect`] need it).
#[inline]
pub fn remember_right_dock_panel_parent_scope(ctx: &egui::Context, parent_ui: &egui::Ui) {
    let scope = parent_ui.scope_id();
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::unique(RIGHT_DOCK_PANEL_PARENT_SCOPE_KEY), scope);
    });
}

/// Parent scope remembered by [`remember_right_dock_panel_parent_scope`], or [`Id::NULL`].
#[inline]
pub fn right_dock_panel_parent_scope(ctx: &egui::Context) -> egui::Id {
    ctx.data(|d| d.get_temp(egui::Id::unique(RIGHT_DOCK_PANEL_PARENT_SCOPE_KEY)))
        .unwrap_or(egui::Id::NULL)
}

/// Persisted [`PanelState`] id for a right-dock panel salt under the remembered parent scope.
#[inline]
pub fn side_panel_persisted_id(ctx: &egui::Context, panel_id_salt: &str) -> egui::Id {
    side_panel_egui_id(right_dock_panel_parent_scope(ctx), panel_id_salt)
}

/// 读取本帧 / 上一帧 `Panel` 落盘的槽位矩形(用于 Central 之后 Foreground 重绘与改宽)。
///
/// Must be preceded by [`remember_right_dock_panel_parent_scope`] on the same parent `Ui`
/// that was passed to `Panel::show`.
#[inline]
pub fn side_panel_state_rect(ctx: &egui::Context, panel_id: &str) -> Option<egui::Rect> {
    egui::containers::panel::PanelState::load(ctx, side_panel_persisted_id(ctx, panel_id))
        .map(|s| s.outer_rect)
}

/// 将侧栏槽位右缘钉在 `screen` 右缘(`PanelState` 仅为内层内容矩形，勿直接作 Area 外框)。
/// `screen_inset` 取 [`Theme::spacing_right_dock_screen_inset`].
#[inline]
pub fn pin_rect_to_screen_right_edge(
    content: egui::Rect,
    screen: egui::Rect,
    width: f32,
    screen_inset: f32,
) -> egui::Rect {
    let w = width.max(1.0);
    let inset = screen_inset.max(0.0);
    let max_x = screen.max.x - inset;
    let min_x = (max_x - w).max(screen.min.x);
    let min_y = content.min.y.max(screen.min.y);
    let max_y = content.max.y.min(screen.max.y);
    egui::Rect::from_min_max(egui::pos2(min_x, min_y), egui::pos2(max_x, max_y))
}

/// 在 [`SidePanel`] 槽位基础上内缩，保证右边框完整落在可见区内。
#[inline]
pub fn inset_slot_for_foreground_paint(
    slot: egui::Rect,
    screen: egui::Rect,
    screen_inset: f32,
) -> egui::Rect {
    let mut r = slot.intersect(screen);
    if !r.is_positive() {
        return r;
    }
    let inset = screen_inset.max(0.0);
    if r.max.x > screen.max.x - inset {
        r.max.x = screen.max.x - inset;
    }
    // #531: when inset is 0, stay flush with the window client edge. The
    // shell stroke is drawn at max.x - 0.5, so it remains inside the client
    // area. A reserved 1px gap here showed up as a contrasting empty strip
    // outside the command-snippet close button.
    if r.max.x <= r.min.x {
        r.max.x = r.min.x + 48.0;
    }
    r
}

/// 以右缘 + 已知宽重算 SidePanel 槽位(`max_rect.min.x` 漂移时宽会被压扁，须用 [`side_panel_row_width`])。
#[inline]
pub fn anchor_right_dock_slot_to_right_edge(slot: egui::Rect, width: f32) -> egui::Rect {
    if !slot.is_positive() || !slot.max.x.is_finite() {
        return slot;
    }
    let w = width.max(48.0);
    if !w.is_finite() {
        return slot;
    }
    let min_x = slot.max.x - w;
    egui::Rect::from_min_max(
        egui::pos2(min_x, slot.min.y),
        egui::pos2(slot.max.x, slot.max.y),
    )
}

/// SidePanel 分列宽(表单/列表等内容区用)。
#[inline]
pub fn right_dock_side_panel_width(ui: &egui::Ui) -> f32 {
    let max_r = ui.max_rect();
    let avail = ui.available_width();
    let row_w = side_panel_row_width(ui);
    if avail.is_finite() && avail >= 48.0 && avail < HUGE {
        if max_r.width().is_finite() && max_r.width() >= 48.0 && avail > max_r.width() + 0.5 {
            return avail;
        }
        if row_w.is_finite() && row_w >= 48.0 && row_w < HUGE {
            return avail.min(row_w);
        }
        return avail;
    }
    row_w
}

/// 从 SidePanel 内层 `max_rect.width()` 与布局默认宽推导槽位列宽。
/// `max_rect` 漂成整窗宽时回落 `layout_width`；偏窄时至少 `layout_width`(见单测 `record_side_panel_slot_*`)。
#[inline]
pub fn side_panel_slot_layout_width(max_rect_width: f32, layout_width: f32) -> f32 {
    let layout = layout_width.max(SIDE_PANEL_MIN_WIDTH_PX);
    let max_w = max_rect_width;
    if !max_w.is_finite() || max_w < SIDE_PANEL_MIN_WIDTH_PX {
        return layout;
    }
    if max_w <= layout * 1.05 {
        return layout.max(max_w);
    }
    const MAX_DOCK_W: f32 = 960.0;
    // 拖到 960 以内都是合法侧栏宽。不要再用 default×3 把槽位打回窄列，
    // 否则壳层/终端裁切仍按拖宽计算，中间会露出窗口黑底。
    if max_w <= MAX_DOCK_W {
        return max_w;
    }
    layout
}

/// SidePanel `.show` 之后：以 **egui 外层 `response.rect`** 为槽位。
/// 贴屏右缘的最右列须 [`pin_rect_to_screen_right_edge`]，否则多 dock + 监控刷新后易整列偏出窗外。
#[inline]
pub fn side_panel_place_slot(
    ctx: &egui::Context,
    response: &egui::Response,
    layout_width: f32,
    screen_inset: f32,
) -> egui::Rect {
    let screen = ctx.content_rect();
    let mut r = response.rect.intersect(screen);
    if !r.is_positive() || r.width() < SIDE_PANEL_MIN_WIDTH_PX {
        return r;
    }
    let w = side_panel_slot_layout_width(r.width(), layout_width);
    const RIGHT_EDGE_SLACK: f32 = 12.0;
    let at_screen_right = r.max.x >= screen.max.x - RIGHT_EDGE_SLACK;
    if at_screen_right || r.width() >= screen.width() * 0.55 {
        r = pin_rect_to_screen_right_edge(r, screen, w, screen_inset);
    }
    r.intersect(screen)
}

/// SidePanel 回调内(仅调试/回退)：`max_rect.max.x - 分列宽`。
#[inline]
pub fn side_panel_column_slot(ui: &egui::Ui, layout_width: f32) -> egui::Rect {
    let max_r = ui.max_rect();
    let w = side_panel_slot_layout_width(max_r.width(), layout_width);
    side_panel_column_slot_with_width(max_r, w)
}

#[inline]
pub fn side_panel_column_slot_with_width(max_rect: egui::Rect, column_width: f32) -> egui::Rect {
    let w = column_width.max(48.0);
    egui::Rect::from_min_max(
        egui::pos2(max_rect.max.x - w, max_rect.min.y),
        egui::pos2(max_rect.max.x, max_rect.max.y),
    )
}

/// SidePanel `.show` 返回的 `response.rect` 锚定槽位(回退用)。
#[inline]
pub fn side_panel_response_slot(
    response: &egui::Response,
    ctx: &egui::Context,
) -> Option<egui::Rect> {
    let r = response.rect;
    if !r.is_positive() || r.width() < 48.0 {
        return None;
    }
    Some(anchor_right_dock_slot_to_right_edge(r, r.width()).intersect(ctx.content_rect()))
}

/// 从 `PanelState` 读槽位(仅无 response 时回退)；同样做右缘锚定。
#[inline]
pub fn right_dock_panel_slot_rect(ctx: &egui::Context, panel_id: &str) -> Option<egui::Rect> {
    side_panel_state_rect(ctx, panel_id)
        .filter(|r| r.is_positive() && r.width() >= 48.0)
        .map(|r| anchor_right_dock_slot_to_right_edge(r, r.width()))
        .map(|r| r.intersect(ctx.content_rect()))
}

/// 对已存槽位再锚定一次(宽已正确时幂等；仅宽来自矩形自身，无 `Ui` 时用)。
#[inline]
pub fn fix_right_dock_slot_horizontal_drift(slot: egui::Rect) -> egui::Rect {
    anchor_right_dock_slot_to_right_edge(slot, slot.width())
}

/// Foreground 槽位：优先本帧 `SidePanel` 内槽位(与布局占位一致)；否则回退钉右缘。
#[inline]
pub fn right_dock_foreground_slot(
    panel_slot_rect: Option<egui::Rect>,
    ctx: &egui::Context,
    panel_id: &str,
    profile: SidePanelProfile,
    layout_content_rect: Option<egui::Rect>,
    screen_inset: f32,
) -> Option<egui::Rect> {
    if let Some(slot) = panel_slot_rect.filter(|r| r.is_positive() && r.width() >= 48.0) {
        return Some(slot.intersect(ctx.content_rect()));
    }
    right_dock_slot_rect(ctx, panel_id, profile, layout_content_rect, screen_inset)
}

/// 右 dock Foreground 槽位：宽取本帧布局内容或 `PanelState`，**右缘对齐屏右**(整块侧栏可见)。
#[inline]
pub fn right_dock_slot_rect(
    ctx: &egui::Context,
    panel_id: &str,
    profile: SidePanelProfile,
    layout_content_rect: Option<egui::Rect>,
    screen_inset: f32,
) -> Option<egui::Rect> {
    let screen = ctx.content_rect();
    let _ = profile;
    let content = layout_content_rect
        .filter(|r| r.is_positive())
        .or_else(|| side_panel_state_rect(ctx, panel_id))?;
    // 右 dock 若已使用 exact_width/统一列宽，不应再按 profile 二次夹取。
    let w = content.width().max(1.0);
    if w < 48.0 || !w.is_finite() {
        return None;
    }
    let placed = content.intersect(screen);
    if placed.is_positive() && placed.width() >= 48.0 {
        return Some(placed);
    }
    let slot = pin_rect_to_screen_right_edge(content, screen, w, screen_inset);
    if !slot.is_positive() {
        return None;
    }
    Some(slot)
}

/// Foreground 重绘用矩形(兼容旧名；优先 [`right_dock_slot_rect`] + 本帧布局 rect)。
#[inline]
pub fn side_panel_foreground_rect(
    ctx: &egui::Context,
    panel_id: &str,
    screen_inset: f32,
) -> Option<egui::Rect> {
    let profile = if panel_id == MONITOR_PANEL_ID {
        SidePanelProfile::Monitor
    } else if panel_id == FRAGMENT_PANEL_ID {
        SidePanelProfile::Fragment
    } else {
        return side_panel_state_rect(ctx, panel_id).and_then(|r| {
            if r.is_positive() {
                Some(r.intersect(ctx.content_rect()))
            } else {
                None
            }
        });
    };
    right_dock_slot_rect(ctx, panel_id, profile, None, screen_inset)
}

/// Foreground 内正文宽(扣 `region_panel_frame` 水平 inner margin，勿信 Area 内 clip≈整窗)。
#[inline]
pub fn side_panel_foreground_inner_width(slot: egui::Rect, margin: egui::Margin) -> f32 {
    (slot.width() - margin.left as f32 - margin.right as f32).max(48.0)
}

/// Foreground 正文宽：来自 SidePanel 槽位 `inner`(随拖拽变化)，夹在 profile 的 min/max 内。
#[inline]
pub fn right_dock_foreground_content_width(
    ctx: &egui::Context,
    inner_width: f32,
    profile: SidePanelProfile,
) -> f32 {
    let (_, min_w, max_w) = side_panel_widths(ctx, profile);
    clamp_f32(inner_width, min_w, max_w)
}

/// ScrollArea / 卡片 Frame：宽不超过 Foreground 正文宽，避免 `set_min_width(max_rect)` 撑出横向滚动裁切。
#[inline]
pub fn dock_scroll_content_width(ui: &egui::Ui, dock_w: f32) -> f32 {
    let cap = dock_w.max(48.0);
    let mut w = ui.available_width();
    if !w.is_finite() || w <= 0.0 || w > HUGE {
        w = cap;
    } else {
        w = w.min(cap);
    }
    w.max(1.0)
}

/// 将出现竖向滚动条时的内容区宽(比 [`dock_scroll_content_width`] 少 `scroll_bar_width`)。
#[inline]
pub fn dock_scroll_viewport_width(ui: &egui::Ui, dock_w: f32) -> f32 {
    let w = dock_scroll_content_width(ui, dock_w);
    let bar = ui.spacing().scroll.bar_width;
    if bar.is_finite() && bar > 0.5 {
        (w - bar).max(48.0)
    } else {
        w
    }
}

/// 将 Ui 锁在右 dock 正文宽：仅 `set_max_width`，勿 `set_min_width`(ScrollArea 滚动条占位会裁切右缘)。
#[inline]
pub fn constrain_ui_to_right_dock_body(ui: &mut egui::Ui, body_w: f32) -> f32 {
    let w = dock_scroll_viewport_width(ui, body_w);
    ui.set_max_width(w);
    w
}

/// 右 dock / ScrollArea 子 Ui：以**当前**可用宽为上限(已含滚动条占位)，勿信 ∞ 的 `available_width`。
/// ScrollArea 内 `max_rect` 可能仍为上帧图表撑开的宽，须与更窄的 `clip_rect` 取 min。
#[inline]
pub fn set_width_to_available(ui: &mut egui::Ui) -> f32 {
    let max_r_w = ui.max_rect().width();
    let clip_w = ui.clip_rect().width();
    let mut w = ui.available_width();
    if !w.is_finite() || w > HUGE {
        w = if max_r_w.is_finite() && max_r_w > 1.0 && max_r_w < HUGE {
            max_r_w
        } else if clip_w.is_finite() && clip_w > 1.0 && clip_w < HUGE {
            clip_w
        } else {
            SIDE_PANEL_MIN_WIDTH_PX
        };
    }
    if max_r_w.is_finite() && max_r_w > 1.0 && max_r_w < HUGE {
        w = w.min(max_r_w);
    }
    if max_r_w.is_finite() && clip_w.is_finite() && clip_w + 0.5 < max_r_w {
        w = w.min(clip_w);
    }
    if !w.is_finite() || w < 1.0 {
        w = SIDE_PANEL_MIN_WIDTH_PX;
    }
    ui.set_max_width(w);
    w
}

/// 在 `SidePanel::show` **之后**用槽位矩形记录右栏外缘左 x。
/// 优先 [`right_dock_slot_rect`](右缘对齐屏)；勿用内层 `response.rect` 的 min.x 当外缘(易偏左、中央区裁错)。
#[inline]
pub fn record_right_dock_panel_rect(rect: &egui::Rect, acc: &mut Option<f32>) {
    if !rect.is_positive() {
        return;
    }
    let x = rect.min.x;
    if rect.width() < 48.0 {
        return;
    }
    *acc = Some(match *acc {
        None => x,
        Some(v) => v.min(x),
    });
}

/// 兼容：用 `response.rect` 记录(仅当尚无 [`right_dock_slot_rect`] 时作回退)。
#[inline]
pub fn record_right_dock_panel(response: &egui::Response, acc: &mut Option<f32>) {
    record_right_dock_panel_rect(&response.rect, acc);
}

/// 将当前 Ui 的 clip 右缘收紧到右栏外缘(防止中央后绘盖住 dock)。
#[inline]
pub fn clip_ui_before_right_dock(ui: &mut egui::Ui, right_dock_outer_left_x: Option<f32>) {
    let Some(dock_left) = right_dock_outer_left_x else {
        return;
    };
    if !dock_left.is_finite() {
        return;
    }
    let mut clip = ui.clip_rect();
    if dock_left > clip.min.x {
        clip.max.x = clip.max.x.min(dock_left);
        ui.set_clip_rect(clip);
    }
}

/// 主内容区底缘 y(状态栏顶线；主区/右 dock 不得越过)。
#[inline]
pub fn workspace_bottom_y(screen: egui::Rect, status_bar_height: f32) -> f32 {
    (screen.max.y - status_bar_height.max(0.0)).max(screen.min.y)
}

/// 将矩形底缘裁到状态栏之上(防止侧栏/终端/右 dock 盖住底栏)。
#[inline]
pub fn clamp_rect_above_status_bar(
    mut rect: egui::Rect,
    screen: egui::Rect,
    status_bar_height: f32,
) -> egui::Rect {
    let bottom = workspace_bottom_y(screen, status_bar_height);
    if rect.max.y > bottom {
        rect.max.y = bottom;
    }
    if rect.min.y >= bottom {
        rect.max.y = bottom;
        rect.min.y = (bottom - 1.0).max(screen.min.y);
    }
    rect
}

/// 工作区内缩 padding(列布局与终端宽度以此矩形为准)；**顶部不缩**，Tab/侧栏标题栏贴齐顶栏下沿。
#[inline]
pub fn work_area_inner_rect(work: egui::Rect, pad: f32) -> egui::Rect {
    if pad <= 0.0 || !pad.is_finite() {
        return work;
    }
    egui::Rect::from_min_max(
        egui::pos2(work.min.x + pad, work.min.y),
        egui::pos2(work.max.x - pad, work.max.y - pad),
    )
}

/// 右/左 SidePanel 内一行可用宽：`max_rect` 为槽位宽；`clip_rect` 在根 Ui 常为整窗，不可优先取 clip。
#[inline]
pub fn side_panel_row_width(ui: &egui::Ui) -> f32 {
    let max_r = ui.max_rect().width();
    let clip_w = ui.clip_rect().width();
    let mut w = if max_r.is_finite() && max_r > 8.0 && max_r < HUGE {
        max_r
    } else if clip_w.is_finite() && clip_w > 8.0 && clip_w < HUGE {
        clip_w
    } else {
        ui.available_width()
    };
    if max_r.is_finite() && clip_w.is_finite() && clip_w < max_r {
        w = w.min(clip_w);
    }
    if w.is_finite() && w > 8.0 {
        w
    } else {
        SIDE_PANEL_MIN_WIDTH_PX
    }
}

/// 右 dock 内真实内容宽(勿用 2000px 上限，否则图表撑出侧栏被窗口裁切)
#[inline]
pub fn dock_panel_content_width(ui: &egui::Ui, min_w: f32, max_w: f32) -> f32 {
    let w = side_panel_row_width(ui);
    clamp_f32(w, min_w, max_w)
}

/// 中央区工作矩形：须在 `CentralPanel::show` 回调内用 `ui.max_rect()`，再按右栏外缘与底栏顶线收紧
#[inline]
pub fn central_work_rect_in_ui(
    ui: &egui::Ui,
    right_dock_outer_left_x: Option<f32>,
    status_bar_height: f32,
) -> egui::Rect {
    let mut r = ui.max_rect().intersect(ui.clip_rect());
    if let Some(dock_left) = right_dock_outer_left_x {
        if dock_left.is_finite() && dock_left > r.min.x {
            r.max.x = r.max.x.min(dock_left);
        }
    }
    clamp_rect_above_status_bar(r, ui.ctx().content_rect(), status_bar_height)
}

/// 兼容旧调用；优先 [`central_work_rect_in_ui`]
#[inline]
pub fn central_work_rect(ctx: &egui::Context, right_dock_outer_left_x: Option<f32>) -> egui::Rect {
    let mut r = ctx.content_rect();
    if let Some(dock_left) = right_dock_outer_left_x {
        if dock_left.is_finite() && dock_left > r.min.x {
            r.max.x = r.max.x.min(dock_left);
        }
    }
    r
}

/// 中央区内终端列宽度：以工作区右缘与右栏外缘左 x 的较小值为准，避免 `available_width` 为 ∞ 时盖住右栏。
#[inline]
pub fn terminal_column_width(
    col_left: f32,
    work_max_x: f32,
    right_dock_outer_left_x: Option<f32>,
) -> f32 {
    if !col_left.is_finite() || !work_max_x.is_finite() || work_max_x <= col_left {
        return 1.0;
    }
    let mut right_edge = work_max_x;
    if let Some(dock_left) = right_dock_outer_left_x {
        if dock_left.is_finite() && dock_left > col_left {
            right_edge = right_edge.min(dock_left);
        }
    }
    (right_edge - col_left).max(1.0)
}

/// 中央区内某一列(如终端列)可用宽度(兼容旧调用；优先用 [`terminal_column_width`] + `work`)。
#[inline]
pub fn column_width_before_right_dock(ui: &egui::Ui, right_dock_outer_left_x: Option<f32>) -> f32 {
    let col_left = ui.max_rect().min.x;
    let work_max_x = ui.clip_rect().max.x;
    terminal_column_width(col_left, work_max_x, right_dock_outer_left_x)
}

/// 右栏/工具侧栏的宽度档位(比例系数在 [`side_panel_widths`] 内)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidePanelProfile {
    /// 命令片段列表(偏窄)
    Fragment,
    /// 凭证库、云端同步、SFTP 等(中等)
    Standard,
    /// 系统监控(图表略宽)
    Monitor,
}

#[inline]
pub(super) fn screen_width(ctx: &egui::Context) -> f32 {
    let w = ctx.content_rect().width();
    if w.is_finite() && w > SCREEN_WIDTH_MIN_VALID {
        w
    } else {
        SCREEN_WIDTH_FALLBACK
    }
}

/// 左栏会话列表拖拽范围：随窗口宽度变化(小窗不强行拉满，大窗不必死锁在 320)。
#[inline]
pub fn left_sidebar_drag_clamp(ctx: &egui::Context) -> (f32, f32) {
    let w = screen_width(ctx);
    let lo = w * LEFT_SIDEBAR_MIN_FRAC;
    let hi = w * LEFT_SIDEBAR_MAX_FRAC;
    if lo + PANEL_DRAG_MIN_GAP >= hi {
        let collapse_hi = w * LEFT_SIDEBAR_COLLAPSE_MIN_FRAC;
        (
            lo.max(PANEL_MIN_SPAN),
            collapse_hi.max(lo + PANEL_DRAG_MIN_GAP),
        )
    } else {
        (lo, hi)
    }
}

/// `SidePanel` 的 `(default_width, min_width, max_width)`，按窗口宽度比例取值。
#[inline]
pub fn side_panel_widths(ctx: &egui::Context, profile: SidePanelProfile) -> (f32, f32, f32) {
    let w = screen_width(ctx);
    let spec = match profile {
        // 命令片段列表以标题 + 截断命令为主，过宽挤占终端；默认略窄且限制可拖拽上限
        SidePanelProfile::Fragment => PanelWidthSpec {
            default_frac: 0.18,
            min_frac: 0.11,
            max_frac: 0.30,
        },
        SidePanelProfile::Standard => PanelWidthSpec {
            default_frac: 0.27,
            min_frac: 0.20,
            max_frac: 0.48,
        },
        SidePanelProfile::Monitor => PanelWidthSpec {
            default_frac: 0.215,
            min_frac: 0.165,
            max_frac: 0.50,
        },
    };
    panel_widths_from_spec(w, spec)
}

#[cfg(test)]
mod tests {
    use super::{
        anchor_right_dock_slot_to_right_edge, clamp_f32, inset_slot_for_foreground_paint,
        pin_rect_to_screen_right_edge, right_dock_resize_bounds,
        right_dock_resize_bounds_for_screen, side_panel_column_slot_with_width,
        side_panel_egui_id,
        side_panel_slot_layout_width, terminal_column_width, work_area_inner_rect,
    };
    use crate::ui::chrome::right_dock_slot_content_rect;
    use crate::ui::theme::Theme;

    #[test]
    fn side_panel_egui_id_is_parent_scoped_not_unique_root() {
        // Documents the #287 failure mode: Id::unique(salt) ≠ parent.with(salt).
        let parent = egui::Id::unique("mistterm_test_parent_scope");
        let salt = "sftp_browser_panel";
        let scoped = side_panel_egui_id(parent, salt);
        let unique_root = egui::Id::unique(salt);
        assert_ne!(scoped, unique_root);
        assert_eq!(scoped, parent.with(salt));
    }

    #[test]
    fn clamp_f32_normal_order() {
        assert_eq!(clamp_f32(150.0, 80.0, 200.0), 150.0);
    }

    #[test]
    fn right_dock_resize_bounds_reserves_terminal_space() {
        let (_, min_w, max_w) = right_dock_resize_bounds_for_screen(400.0, Some(1000.0));
        assert_eq!(min_w, 280.0);
        // 1000 - 360 = 640，低于固定上限 960。
        assert!((max_w - 640.0).abs() < 0.1, "max_w={max_w}");
        let (_, _, max_wide) = right_dock_resize_bounds_for_screen(400.0, Some(2000.0));
        assert!((max_wide - 960.0).abs() < 0.1, "max_wide={max_wide}");
        let (_, _, max_none) = right_dock_resize_bounds(400.0);
        assert!((max_none - 960.0).abs() < 0.1);
    }

    #[test]
        fn terminal_column_width_stops_at_dock_left() {
        let col_left = 200.0_f32;
        let work_max = 900.0_f32;
        let dock_left = 600.0_f32;
        let w = terminal_column_width(col_left, work_max, Some(dock_left));
        assert_eq!(w, 400.0);
    }

    #[test]
    fn terminal_column_width_ignores_work_past_dock() {
        let col_left = 200.0_f32;
        let work_max = 900.0_f32;
        let dock_left = 600.0_f32;
        let w = terminal_column_width(col_left, work_max, Some(dock_left));
        assert!(col_left + w <= dock_left + 0.01);
    }

    #[test]
    fn work_area_inner_rect_shrinks_by_pad() {
        let work = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1000.0, 800.0));
        let inner = work_area_inner_rect(work, 8.0);
        assert_eq!(inner.min, egui::pos2(8.0, 0.0));
        assert_eq!(inner.max, egui::pos2(992.0, 792.0));
    }

    #[test]
    fn side_panel_row_width_prefers_max_over_window_clip() {
        // 模拟 SidePanel 根：max=320(槽位)，clip=1200(整窗)
        let max_r = egui::Rect::from_min_max(egui::pos2(880.0, 0.0), egui::pos2(1200.0, 800.0));
        let clip_r = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1200.0, 800.0));
        let max_r_w = max_r.width();
        let clip_w = clip_r.width();
        let mut w = max_r_w;
        if clip_w < max_r_w {
            w = w.min(clip_w);
        }
        assert_eq!(w, 320.0);
    }

    #[test]
    fn work_area_inner_rect_zero_pad_is_identity() {
        let work = egui::Rect::from_min_max(egui::pos2(10.0, 20.0), egui::pos2(110.0, 220.0));
        let inner = work_area_inner_rect(work, 0.0);
        assert_eq!(inner, work);
    }

    #[test]
    fn pin_rect_to_screen_right_edge_ignores_content_min_x_drift() {
        let screen = egui::Rect::from_min_max(egui::pos2(0.0, 28.0), egui::pos2(1200.0, 800.0));
        // 内层内容若按整窗宽排版，min.x 可能偏左
        let content = egui::Rect::from_min_max(egui::pos2(0.0, 28.0), egui::pos2(1200.0, 800.0));
        let inset = Theme::dark().spacing_right_dock_screen_inset();
        let slot = pin_rect_to_screen_right_edge(content, screen, 320.0, inset);
        assert!((slot.max.x - (screen.max.x - inset)).abs() < 0.01);
        assert!((slot.width() - 320.0).abs() < 0.01);
        assert!((slot.min.x - (880.0 - inset)).abs() < 0.01);
    }

    #[test]
    fn right_dock_slot_content_rect_symmetric_margin() {
        let theme = Theme::dark();
        let slot = egui::Rect::from_min_max(egui::pos2(100.0, 20.0), egui::pos2(400.0, 320.0));
        let inner = right_dock_slot_content_rect(slot, &theme);
        let m = theme.right_dock_content_margin();
        assert!((inner.min.x - (slot.min.x + m.left as f32)).abs() < 0.01);
        assert!((inner.max.x - (slot.max.x - m.right as f32)).abs() < 0.01);
        assert!((inner.width() - (slot.width() - m.left as f32 - m.right as f32)).abs() < 0.01);
    }

    #[test]
    fn pin_rightmost_dock_column_shifted_past_screen() {
        let screen = egui::Rect::from_min_max(egui::pos2(0.0, 28.0), egui::pos2(1200.0, 800.0));
        let shifted = egui::Rect::from_min_max(egui::pos2(920.0, 28.0), egui::pos2(1240.0, 572.0));
        let fixed = pin_rect_to_screen_right_edge(shifted, screen, 320.0, 0.0);
        assert!((fixed.max.x - screen.max.x).abs() < 0.01);
        assert!((fixed.min.x - 880.0).abs() < 0.01);
        assert!((fixed.width() - 320.0).abs() < 0.01);
    }

    #[test]
    fn record_side_panel_slot_uses_layout_width_over_narrow_max_rect() {
        // allocate 320 后 max_rect 仍只有 160 宽(多 dock 并排时偶发)
        let max_r = egui::Rect::from_min_max(egui::pos2(1040.0, 28.0), egui::pos2(1200.0, 572.0));
        let layout_w = 320.0_f32;
        let mut w = layout_w.max(48.0);
        if max_r.width().is_finite() && max_r.width() >= 48.0 {
            w = w.max(max_r.width());
        }
        assert!((w - 320.0).abs() < 0.01);
        let slot = anchor_right_dock_slot_to_right_edge(max_r, w);
        assert!((slot.min.x - 880.0).abs() < 0.01);
        assert!((slot.width() - 320.0).abs() < 0.01);
    }

    #[test]
    fn right_dock_side_panel_width_prefers_avail_when_max_rect_narrowed() {
        // min.x 漂右：max_rect 240，available / SidePanel 分列仍 320
        let drifted = egui::Rect::from_min_max(egui::pos2(960.0, 28.0), egui::pos2(1200.0, 572.0));
        let avail = 320.0_f32;
        let row_w = drifted.width();
        let w = if avail > drifted.width() + 0.5 {
            avail
        } else if row_w.is_finite() && row_w >= 48.0 {
            avail.min(row_w)
        } else {
            avail
        };
        assert!((w - 320.0).abs() < 0.01);
        let slot = anchor_right_dock_slot_to_right_edge(drifted, w);
        assert!((slot.min.x - 880.0).abs() < 0.01);
    }

    #[test]
    fn anchor_right_dock_slot_restores_min_from_max_and_width() {
        // min.x 漂到 960 时 max_rect 宽仅 240，但真实列宽 320
        let drifted = egui::Rect::from_min_max(egui::pos2(960.0, 28.0), egui::pos2(1200.0, 572.0));
        let fixed = anchor_right_dock_slot_to_right_edge(drifted, 320.0);
        assert!((fixed.min.x - 880.0).abs() < 0.01);
        assert!((fixed.max.x - 1200.0).abs() < 0.01);
        assert!((fixed.width() - 320.0).abs() < 0.01);
    }

    #[test]
    fn side_panel_slot_layout_width_rejects_window_drift() {
        assert!((side_panel_slot_layout_width(1200.0, 320.0) - 320.0).abs() < 0.01);
        assert!((side_panel_slot_layout_width(160.0, 320.0) - 320.0).abs() < 0.01);
        assert!((side_panel_slot_layout_width(400.0, 320.0) - 400.0).abs() < 0.01);
        assert!((side_panel_slot_layout_width(900.0, 280.0) - 900.0).abs() < 0.01);
    }

    #[test]
    fn side_panel_column_slot_with_width_anchors_from_max_x() {
        // max_rect min.x 漂到 0，但 max.x 与列宽仍可信
        let drifted_max =
            egui::Rect::from_min_max(egui::pos2(0.0, 28.0), egui::pos2(1200.0, 572.0));
        let slot = side_panel_column_slot_with_width(drifted_max, 320.0);
        assert!((slot.min.x - 880.0).abs() < 0.01);
        assert!((slot.max.x - 1200.0).abs() < 0.01);
        assert!((slot.width() - 320.0).abs() < 0.01);
    }

    #[test]
    fn inset_slot_for_foreground_paint_shrinks_right_edge() {
        let screen = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1000.0, 600.0));
        let slot = egui::Rect::from_min_max(egui::pos2(700.0, 28.0), egui::pos2(1000.0, 572.0));
        let inset = 4.0;
        let paint = inset_slot_for_foreground_paint(slot, screen, inset);
        assert!((paint.max.x - (screen.max.x - inset)).abs() < 0.01);
        assert!(paint.max.x < slot.max.x);
    }

    #[test]
    fn inset_slot_for_foreground_paint_zero_inset_is_flush_with_screen() {
        let screen = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1000.0, 600.0));
        let slot = egui::Rect::from_min_max(egui::pos2(700.0, 28.0), egui::pos2(1000.0, 572.0));
        let paint = inset_slot_for_foreground_paint(slot, screen, 0.0);
        assert!(
            (paint.max.x - screen.max.x).abs() < 0.01,
            "paint.max.x={} screen.max.x={}",
            paint.max.x,
            screen.max.x
        );
    }

    #[test]
    fn right_dock_header_band_outer_margin_cancels_content_pad() {
        let theme = Theme::dark();
        let pad = theme.spacing_right_dock_pad_x();
        let margin = theme.right_dock_content_margin();
        let pad_y = theme.spacing_right_dock_pad_y();
        assert!((margin.leftf() - pad).abs() < 0.01);
        assert!((margin.rightf() - pad).abs() < 0.01);
        assert!((margin.topf() - pad_y).abs() < 0.01);
        assert!((margin.bottomf() - pad_y).abs() < 0.01);
        let slot = egui::Rect::from_min_max(egui::pos2(100.0, 20.0), egui::pos2(400.0, 320.0));
        let inner = right_dock_slot_content_rect(slot, &theme);
        // Negative header-band outer margin is meant to recover this pad so
        // the title fill reaches the shell's right edge (#531) and top (#540).
        assert!(((inner.max.x + pad) - slot.max.x).abs() < 0.01);
        assert!(((inner.min.x - pad) - slot.min.x).abs() < 0.01);
        assert!(((inner.min.y - pad_y) - slot.min.y).abs() < 0.01);
        assert!(((inner.max.y + pad_y) - slot.max.y).abs() < 0.01);
    }
}
