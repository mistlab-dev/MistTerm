//! 侧边栏
//!
//! 显示会话列表、新建/删除会话等操作

use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};
use crate::core::session::SessionManager;
use crate::core::session_list::{
    connection_status_label, dedupe_sessions_for_connection_list,
    session_matches_connection_search, session_group_key, sort_sessions_keeping_groups,
};
use crate::core::team::TeamServer;
use crate::core::session_sort::SessionSortBy;
use crate::ui::layout_util;
use crate::ui::theme::Theme;

pub struct SidebarOutput {
    pub response: egui::Response,
    pub selected_session_id: Option<String>,
    pub delete_session_id: Option<String>,
    pub edit_session_id: Option<String>,
    /// 右键「打开 / 再开标签」：为该连接新开终端，不切换聚焦已有标签。
    pub open_new_tab_session_id: Option<String>,
    pub create_session_clicked: bool,
    pub collapse_clicked: bool,
    pub view_log_session_id: Option<String>,
    pub connect_team_server_key: Option<String>,
    /// 连接栏「本机终端」入口（不写入 sessions.json）
    pub local_shell_clicked: bool,
}

/// 左栏整列(导入条 + 圆角面板)的附加动作
pub struct SidebarColumnActions {
    pub open_ssh_import: bool,
    pub dismiss_ssh_banner: bool,
}

/// #390：侧栏会话行的 Agent 状态徽标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentBadge {
    /// 等审批/输入/凭据（标红）。
    Blocked,
    /// 运行中（进度圈/旋转点）。
    Working,
    /// 已完成，结果未看（标绿）。
    Done,
    /// 失败（标红叉语义）。
    Error,
}

/// 侧边栏组件
pub struct Sidebar;

impl Sidebar {
    /// 左栏整列：SSH 导入条(可选)→ 圆角连接面板([`Sidebar::show`])
    pub fn show_column(
        ui: &mut egui::Ui,
        layout_h: f32,
        sidebar_width: f32,
        ssh_import_banner_dismissed: bool,
        ssh_pending_imports: usize,
        session_manager: &SessionManager,
        selected_id: &Option<String>,
        search_query: &mut String,
        filter: &mut String,
        sort_by: &mut SessionSortBy,
        connected_sessions: &HashSet<String>,
        connecting_sessions: &HashSet<String>,
        sessions_with_tabs: &HashSet<String>,
        team_servers: &[TeamServer],
        search_field_id: egui::Id,
        theme: &Theme,
        agent_states: &HashMap<String, AgentBadge>,
    ) -> (SidebarOutput, SidebarColumnActions) {
        let mut actions = SidebarColumnActions {
            open_ssh_import: false,
            dismiss_ssh_banner: false,
        };
        ui.set_width(sidebar_width);
        ui.set_min_height(layout_h);
        if !ssh_import_banner_dismissed && ssh_pending_imports > 0 {
            if let Some(act) =
                crate::ui::chrome::ssh_import_sidebar_banner(ui, theme, ssh_pending_imports)
            {
                if act.import {
                    actions.open_ssh_import = true;
                }
                if act.dismiss {
                    actions.dismiss_ssh_banner = true;
                }
            }
        }
        let panel_h = ui.available_height().max(120.0);
        let panel = crate::ui::chrome::sidebar_panel_frame(theme).show(ui, |ui| {
            // 内容宽必须等于面板内实际可用宽：`set_width(sidebar_width)` 只改 desired
            // size，Frame 底色仍按 `available_rect` 铺满，两者差几像素就会在标题带右端
            // 留下一条比带底色更亮的竖缝(被看成「多出来一条线」)。
            let inner_w = ui.available_width().max(120.0);
            ui.set_width(inner_w);
            ui.set_min_height(panel_h);
            ui.set_height(panel_h);
            Self::show(
                ui,
                panel_h,
                session_manager,
                selected_id,
                search_query,
                filter,
                sort_by,
                connected_sessions,
                connecting_sessions,
                sessions_with_tabs,
                team_servers,
                search_field_id,
                theme,
                agent_states,
            )
        });
        let shell = panel.response.rect;
        // 标题带右端补齐。
        //
        // `frame_right_dock_header_band` 的内边距(6) 比面板内边距(4) 大，带底色的填充
        // 右端比面板右边缘短 6px，标题行右端于是漏出一条比带底色亮一档的竖缝，单独看
        // 就像「多出来一条线」。面板 rect 这时已确定，按同一底色把这段补上（该 6px 内
        // 只有背景，不压标题与收起钮）。
        let sliver_w = theme.spacing_panel_title_pad_x();
        let band_top = shell.top() - theme.spacing_right_dock_pad_y();
        let band_bottom = band_top + theme.size_panel_header_row_h();
        if shell.width() > sliver_w * 2.0 {
            let sliver = egui::Rect::from_min_max(
                egui::pos2(shell.right() - sliver_w, band_top),
                egui::pos2(shell.right(), band_bottom),
            );
            ui.painter()
                .with_clip_rect(shell.expand(1.0))
                .rect_filled(sliver, 0.0, theme.color_panel_header_band_fill());
        }
        crate::ui::chrome::paint_region_panel_shell_border(ui.painter(), shell, theme, true);
        (panel.inner, actions)
    }

    /// 显示侧边栏
    /// 
    /// 返回双击事件响应
    pub fn show(
        ui: &mut egui::Ui,
        panel_h: f32,
        session_manager: &SessionManager,
        selected_id: &Option<String>,
        search_query: &mut String,
        filter: &mut String,
        sort_by: &mut SessionSortBy,
        connected_sessions: &HashSet<String>,
        connecting_sessions: &HashSet<String>,
        sessions_with_tabs: &HashSet<String>,
        team_servers: &[TeamServer],
        search_field_id: egui::Id,
        theme: &Theme,
        agent_states: &HashMap<String, AgentBadge>,
    ) -> SidebarOutput {
        // 占满宿主分配的侧栏列宽(勿再 cap 200px，否则列宽 > 内容宽会出现一条空白缝)
        let width = layout_util::finite_avail_minus(
            ui,
            0.0,
            160.0,
            ui.max_rect().width().max(160.0),
        );
        let mut selected_session_id = None;
        let mut delete_session_id = None;
        let mut edit_session_id = None;
        let mut open_new_tab_session_id = None;
        let mut create_session_clicked = false;
        let mut collapse_clicked = false;
        let mut view_log_session_id = None;
        let mut connect_team_server_key: Option<String> = None;
        let mut local_shell_clicked = false;

        let body_h = panel_h.max(120.0);
        let response = ui.allocate_ui_with_layout(
            egui::vec2(width, body_h),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_height(body_h);
                ui.set_height(body_h);
                let _ = theme.frame_right_dock_header_band().show(ui, |ui| {
                        crate::ui::chrome::dock_header_horizontal(ui, theme, |ui| {
                            ui.spacing_mut().item_spacing.x = theme.spacing_status_left_gap();
                            let ctx = ui.ctx().clone();
                            crate::ui::chrome::panel_header_title_leading(
                                ui,
                                theme,
                                crate::ui::icons::IconId::Plug,
                                crate::i18n::tr(&ctx, "Connections", "连接"),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = theme.spacing_tool_btn_gap();
                                // #376 #6：标题行只留收起钮；「+ 新建」按产品要求下移到搜索行右侧。
                                if crate::ui::chrome::sidebar_collapse_button(ui, theme)
                                    .on_hover_text(crate::i18n::tr(
                                        &ctx,
                                        "Collapse connection panel",
                                        "收起连接栏",
                                    ))
                                    .clicked()
                                {
                                    collapse_clicked = true;
                                }
                            });
                        });
                    });
                crate::ui::chrome::right_dock_header_divider(ui, theme);
                // 与命令片段面板一致：分隔线后留出一段呼吸空间，再进入搜索区
                ui.add_space(theme.spacing_dock_section_gap());

                // 搜索框 + 「＋新建」同一行：搜索框吃掉按钮和间距之外的全部宽度。
                // 按钮宽度必须取真实值(panel_header_new_button_width)，
                // 用 size_panel_header_btn_min_w 扣减会低估，行超宽 → 侧栏被顶宽。
                let row_w = width.max(120.0);
                let ctx = ui.ctx().clone();
                let new_label = crate::i18n::tr(&ctx, "New", "新建");
                let new_btn_w = crate::ui::chrome::panel_header_new_button_width(ui, theme, &new_label);
                // 横间距与上下留白同一档(dock_control_gap)，3px 的工具按钮间距在这里贴得太紧，
                // 灰框与蓝按钮几乎共用一条边。
                let btn_gap = theme.spacing_dock_control_gap();
                let search_w = (row_w - new_btn_w - btn_gap).max(96.0);
                let hint = crate::i18n::tr(
                    ui.ctx(),
                    "Search server name / IP",
                    "搜索服务器名称 / IP",
                );
                ui.horizontal(|ui| {
                    ui.set_max_width(row_w);
                    ui.spacing_mut().item_spacing.x = btn_gap;
                    crate::ui::chrome::search_field_boxed(
                        ui,
                        theme,
                        search_field_id,
                        search_query,
                        hint,
                        search_w,
                    );
                    // 按钮要跟搜索框同高：输入框行高 28 > 按钮标准 26，差 2px 会一高一低。
                    let new_btn = crate::ui::chrome::panel_header_new_button_with_label_h(
                        ui,
                        theme,
                        &new_label,
                        theme.size_form_field_h(),
                    )
                    .on_hover_text(format!(
                        "{} · {}",
                        crate::i18n::tr(&ctx, "New session", "新建会话"),
                        crate::platform::accel("N")
                    ));
                    if new_btn.clicked() {
                        create_session_clicked = true;
                    }
                });
                ui.add_space(theme.spacing_dock_control_gap());
                let sort_icon = match *sort_by {
                    SessionSortBy::Name | SessionSortBy::NameDesc => {
                        crate::ui::icons::IconId::SortName
                    }
                    SessionSortBy::LastConnected => crate::ui::icons::IconId::SortRecent,
                    SessionSortBy::CreatedAt => crate::ui::icons::IconId::SortUsage,
                };
                let ctx_owned = ui.ctx().clone();
                let chip_defs: [(&str, &str); 3] = [
                    ("all", crate::i18n::tr(&ctx_owned, "All", "全部")),
                    ("online", crate::i18n::tr(&ctx_owned, "Online", "在线")),
                    ("offline", crate::i18n::tr(&ctx_owned, "Offline", "离线")),
                ];
                let sort_lbl = crate::i18n::session_sort_chip_short(&ctx_owned, *sort_by);
                let sort_hint = crate::i18n::filter_sort_cycle_hint_sessions(&ctx_owned);
                let row = crate::ui::chrome::filter_chip_row_with_sort(
                    ui,
                    theme,
                    &chip_defs,
                    filter.as_str(),
                    sort_icon,
                    sort_lbl,
                    sort_hint,
                );
                if let Some(picked) = row.picked {
                    *filter = picked;
                }
                if row.cycle_sort {
                    *sort_by = match *sort_by {
                        SessionSortBy::Name => SessionSortBy::NameDesc,
                        SessionSortBy::NameDesc => SessionSortBy::LastConnected,
                        SessionSortBy::LastConnected => SessionSortBy::CreatedAt,
                        SessionSortBy::CreatedAt => SessionSortBy::Name,
                    };
                }

                ui.add_space(theme.spacing_dock_control_gap());

                // 固定入口：本机终端（不写入 sessions.json；菜单快捷键仍可用）
                let local_label = crate::i18n::tr(ui.ctx(), "Local Shell", "本机终端");
                let local_q = search_query.trim().to_lowercase();
                let local_visible = local_q.is_empty()
                    || local_label.to_lowercase().contains(&local_q)
                    || "local shell".contains(&local_q)
                    || "localhost".contains(&local_q)
                    || "本机终端".contains(search_query.trim())
                    || "本机".contains(search_query.trim());
                if local_visible {
                    let row_h = theme.size_session_list_row_h();
                    let row_inner_w = layout_util::finite_avail_minus(ui, 0.0, 80.0, width);
                    let (row_rect, response) = ui.allocate_exact_size(
                        egui::vec2(row_inner_w, row_h),
                        egui::Sense::click(),
                    );
                    let bg = if response.hovered() {
                        theme.list_row_hover_bg()
                    } else {
                        egui::Color32::TRANSPARENT
                    };
                    ui.painter()
                        .rect_filled(row_rect, theme.radius_list_item(), bg);
                    let accent = theme.accent_color();
                    let accent_bar = egui::Rect::from_min_max(
                        row_rect.left_top(),
                        egui::pos2(row_rect.left() + 3.0, row_rect.bottom()),
                    );
                    ui.painter().rect_filled(
                        accent_bar,
                        egui::CornerRadius::ZERO,
                        accent.gamma_multiply(0.9),
                    );
                    let mut row_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(row_rect.shrink2(egui::vec2(
                                theme.spacing_list_item_x(),
                                theme.spacing_list_item_y(),
                            )))
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    );
                    let icon_px = theme.font_size_connection_name() + 2.0;
                    let (icon_rect, _) = row_ui.allocate_exact_size(
                        egui::vec2(icon_px, icon_px),
                        egui::Sense::hover(),
                    );
                    crate::ui::icons::paint_icon(
                        ui,
                        icon_rect,
                        crate::ui::icons::IconId::TerminalPrompt,
                        theme.text_secondary(),
                        icon_px,
                    );
                    row_ui.add_space(theme.spacing_tab_dot_text());
                    let text_h = row_ui.available_height();
                    let text_w = row_ui.available_width();
                    let (text_rect, _) =
                        row_ui.allocate_exact_size(egui::vec2(text_w, text_h), egui::Sense::hover());
                    let mut text_ui =
                        row_ui.new_child(egui::UiBuilder::new().max_rect(text_rect).layout(egui::Layout::top_down(egui::Align::Min)));
                    text_ui.set_clip_rect(text_rect);
                    text_ui.spacing_mut().item_spacing.y = 0.0;
                    // selectable 默认会给 Label click+drag，盖住整行 Sense::click，导致只能点到左缘色条。
                    text_ui.add(
                        egui::Label::new(
                            egui::RichText::new(local_label)
                                .size(theme.font_size_connection_name())
                                .color(theme.text_secondary()),
                        )
                        .selectable(false)
                        .truncate()
                        .wrap(),
                    );
                    let sub = format!(
                        "{} · {}",
                        crate::local_shell::default_shell_program(),
                        crate::platform::shortcuts::local_shell_accel()
                    );
                    text_ui.add(
                        egui::Label::new(
                            egui::RichText::new(sub)
                                .size(theme.font_size_caption())
                                .color(theme.color_caption_text()),
                        )
                        .selectable(false)
                        .truncate()
                        .wrap(),
                    );
                    let tip = format!(
                        "{} · {}",
                        crate::i18n::tr(
                            ui.ctx(),
                            "Open a local shell tab (not saved to connections)",
                            "打开本机终端标签（不写入连接列表）",
                        ),
                        crate::platform::shortcuts::local_shell_accel()
                    );
                    let response = response.on_hover_text(tip);
                    // Ignore the second click of a double-click so one gesture opens one tab.
                    if response.clicked() && !response.double_clicked() {
                        local_shell_clicked = true;
                    }
                    ui.add_space(theme.spacing_list_item_gap());
                }

                if !team_servers.is_empty() {
                    ui.add_space(theme.spacing_panel_gap());
                    crate::ui::chrome::label_tag_chip(
                        ui,
                        theme,
                        crate::i18n::tr(ui.ctx(), "Team servers", "团队服务器"),
                        theme.font_size_connection_meta(),
                        theme.color_section_title(),
                    );
                    ui.add_space(theme.spacing_dock_control_gap());
                    for server in team_servers {
                        let row_h = theme.size_session_list_row_h();
                        let row_inner_w = layout_util::finite_avail_minus(ui, 0.0, 80.0, width);
                        let (row_rect, response) = ui.allocate_exact_size(
                            egui::vec2(row_inner_w, row_h),
                            egui::Sense::click(),
                        );
                        let bg = if response.hovered() {
                            theme.list_row_hover_bg()
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        ui.painter().rect_filled(row_rect, theme.radius_list_item(), bg);
                        let mut row_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(row_rect.shrink2(egui::vec2(
                                    theme.spacing_list_item_x(),
                                    theme.spacing_list_item_y(),
                                )))
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        let endpoint =
                            format!("{}@{}:{}", server.username, server.host, server.port);
                        let meta_px = theme.font_size_connection_meta();
                        // 视觉回退 #476：endpoint 宽度按普通字体 galley 量取。
                        let measured_endpoint_w = crate::ui::chrome::measure_readable_host_width(
                            row_ui.ctx(),
                            &endpoint,
                            meta_px,
                            theme.text_tertiary(),
                        );
                        let gap = theme.spacing_sm().max(6.0);
                        let avail = row_ui.available_width();
                        let row_h = row_ui.available_height();
                        let endpoint_w =
                            measured_endpoint_w.min((avail - gap - 36.0).max(28.0));
                        let name_w = (avail - gap - endpoint_w).max(0.0);
                        let (name_rect, _) = row_ui.allocate_exact_size(
                            egui::vec2(name_w, row_h),
                            egui::Sense::hover(),
                        );
                        let mut name_ui = row_ui.new_child(egui::UiBuilder::new().max_rect(
                            name_rect).layout(egui::Layout::left_to_right(egui::Align::Center)),
                        );
                        name_ui.set_clip_rect(name_rect);
                        name_ui.add(
                            egui::Label::new(
                                egui::RichText::new(&server.name)
                                    .size(theme.font_size_connection_name())
                                    .color(theme.text_secondary()),
                            )
                            .selectable(false)
                            .truncate()
                            .wrap(),
                        );
                        row_ui.add_space(gap);
                        let (end_rect, _) = row_ui.allocate_exact_size(
                            egui::vec2(endpoint_w, row_h),
                            egui::Sense::hover(),
                        );
                        let mut end_ui = row_ui.new_child(egui::UiBuilder::new().max_rect(
                            end_rect).layout(egui::Layout::right_to_left(egui::Align::Center)),
                        );
                        end_ui.set_clip_rect(end_rect);
                        // 视觉回退 #476：endpoint 用普通字体句点绘制；字符串本身不变。
                        crate::ui::chrome::readable_host_line(
                            &mut end_ui,
                            &endpoint,
                            meta_px,
                            theme.text_tertiary(),
                        );
                        if response.clicked() {
                            connect_team_server_key = Some(server.list_key());
                        }
                        ui.add_space(theme.spacing_list_item_gap());
                    }
                    ui.add_space(theme.spacing_panel_gap());
                }

                // 会话列表(占满标题/搜索/筛选下方的剩余高度)
                let list_h = ui.available_height().max(80.0);
                egui::ScrollArea::vertical()
                    .id_salt("mistterm_sidebar_sessions")
                    .max_height(list_h)
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                    ui.set_min_width(width);
                    // #247：先按搜索筛，再按主机 ID / host+port+user 去重，再按在线筛选，
                    // 最后组内排序且组标签连续（避免「默认（未分组）」重复）。
                    let searched: Vec<_> = session_manager
                        .list_sessions()
                        .iter()
                        .filter(|s| {
                            if search_query.trim().is_empty() {
                                return true;
                            }
                            // #486：除名称/host/用户名/分组外，还要匹配列表行实际显示的
                            // `host:port` 里的端口（非 22 端口显示 `host:port`；22 仍按
                            // 真实端口命中）。逻辑收口在 session_matches_connection_search。
                            session_matches_connection_search(s, search_query)
                        })
                        .cloned()
                        .collect();
                    let mut sessions =
                        dedupe_sessions_for_connection_list(&searched, connected_sessions);
                    sessions.retain(|s| match filter.as_str() {
                        "online" => connected_sessions.contains(&s.id),
                        "offline" => !connected_sessions.contains(&s.id),
                        _ => true,
                    });
                    sort_sessions_keeping_groups(&mut sessions, *sort_by);
                    
                    if sessions.is_empty() {
                        ui.centered_and_justified(|ui| {
                            let hint_font = theme.font_size_sidebar_control();
                            let hint_color = theme.text_tertiary();
                            let ctx = ui.ctx().clone();
                            if search_query.trim().is_empty() {
                                ui.label(
                                    egui::RichText::new(crate::i18n::tr(
                                        &ctx,
                                        "No sessions yet",
                                        "暂无会话",
                                    ))
                                    .size(hint_font)
                                    .color(hint_color),
                                );
                                ui.add_space(8.0);
                                // #130 实机巡检：筛选「在线」空态只剩淡提示，+ 热区不可见；
                                // 改为主按钮式「新建会话」，保证可发现、可点。
                                let new_btn = crate::ui::chrome::panel_action_primary_button(
                                    ui,
                                    theme,
                                    &crate::i18n::tr(&ctx, "New session", "新建会话",).to_string(),
                                );
                                if new_btn.clicked() {
                                    create_session_clicked = true;
                                }
                            } else {
                                ui.label(
                                    egui::RichText::new(crate::i18n::tr(
                                        &ctx,
                                        "No matching sessions",
                                        "没有匹配的会话",
                                    ))
                                    .size(hint_font)
                                    .color(hint_color),
                                );
                            }
                        });
                    } else {
                        let mut current_group_key: Option<String> = None;
                        for session in &sessions {
                            let gkey = session_group_key(&session.group);
                            if current_group_key.as_ref() != Some(&gkey) {
                                current_group_key = Some(gkey.clone());
                                ui.add_space(theme.spacing_panel_gap());
                                let group_label = crate::i18n::session_group_display_name(
                                    ui.ctx(),
                                    &session.group,
                                );
                                let group_resp = crate::ui::chrome::label_tag_chip(
                                    ui,
                                    theme,
                                    &format!("[{group_label}]"),
                                    theme.font_size_connection_meta(),
                                    theme.color_section_title(),
                                );
                                if gkey.is_empty() {
                                    group_resp.on_hover_text(crate::i18n::tr(
                                        ui.ctx(),
                                        "Default group for new connections. Rename via Edit host.",
                                        "新建连接的默认分组。可在「编辑主机」里改名。",
                                    ));
                                }
                                ui.add_space(theme.spacing_dock_control_gap());
                            }
                            let is_selected = selected_id.as_ref() == Some(&session.id);
                            let row_inner_w = {
                                let a = ui.available_width();
                                if a.is_finite() && a < 10_000.0 {
                                    a
                                } else {
                                    width
                                }
                            };
                            let (row_rect, response) = ui.allocate_exact_size(
                                egui::vec2(row_inner_w, theme.size_session_list_row_h()),
                                egui::Sense::click(),
                            );
                            let bg = if is_selected {
                                theme.color_list_row_selected_fill()
                            } else if response.hovered() {
                                theme.list_row_hover_bg()
                            } else {
                                egui::Color32::TRANSPARENT
                            };
                            ui.painter().rect_filled(
                                row_rect,
                                theme.radius_list_item(),
                                bg,
                            );
                            if is_selected {
                                crate::ui::chrome::paint_sidebar_selection_accent(
                                    ui.painter(),
                                    row_rect,
                                    theme,
                                );
                            }

                            let online = connected_sessions.contains(&session.id);
                            let zh = crate::i18n::language(ui.ctx()) == crate::i18n::UiLanguage::Zh;
                            let now_unix = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(0);
                            let status_text = connection_status_label(
                                zh,
                                online,
                                session.last_connected_at,
                                now_unix,
                            );
                            let mut row_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(row_rect.shrink2(egui::vec2(
                                        theme.spacing_list_item_x(),
                                        theme.spacing_list_item_y(),
                                    )))
                                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            );
                            let connecting = connecting_sessions.contains(&session.id);
                            let accent = theme.session_tab_accent_color(session);
                            // 左侧色条区分会话；圆点仍表示在线状态
                            let accent_bar = egui::Rect::from_min_max(
                                row_rect.left_top(),
                                egui::pos2(row_rect.left() + 3.0, row_rect.bottom()),
                            );
                            ui.painter().rect_filled(
                                accent_bar,
                                egui::CornerRadius::ZERO,
                                accent.gamma_multiply(0.9),
                            );
                            let status_color = if online {
                                theme.green_color()
                            } else if connecting {
                                theme.amber_color()
                            } else {
                                theme.color_tab_offline_dot()
                            };
                            let dot_r = 3.0_f32;
                            let (dot_rect, dot_resp) = row_ui.allocate_exact_size(
                                egui::vec2(dot_r * 2.0, dot_r * 2.0),
                                egui::Sense::hover(),
                            );
                            row_ui
                                .painter()
                                .circle_filled(dot_rect.center(), dot_r, status_color);
                            row_ui.add_space(theme.spacing_tab_dot_text());
                            // #390：Agent 状态徽标。blocked/done 盖在在线圆点右侧，
                            // 比连接状态更醒目；无状态不占位。
                            if let Some(badge) = agent_states.get(&session.id) {
                                let (badge_color, badge_r) = match badge {
                                    AgentBadge::Blocked => (theme.red_color(), 3.5),
                                    AgentBadge::Error => (theme.red_color(), 3.0),
                                    AgentBadge::Done => (theme.green_color(), 3.0),
                                    AgentBadge::Working => (theme.amber_color(), 3.0),
                                };
                                let (badge_rect, badge_resp) = row_ui.allocate_exact_size(
                                    egui::vec2(badge_r * 2.0, badge_r * 2.0),
                                    egui::Sense::hover(),
                                );
                                row_ui
                                    .painter()
                                    .circle_filled(badge_rect.center(), badge_r, badge_color);
                                let badge_tip = match badge {
                                    AgentBadge::Blocked => crate::i18n::tr(
                                        ui.ctx(),
                                        "Agent waiting for you (approval / input)",
                                        "Agent 等待你处理（审批 / 输入）",
                                    ),
                                    AgentBadge::Working => crate::i18n::tr(
                                        ui.ctx(),
                                        "Agent working",
                                        "Agent 运行中",
                                    ),
                                    AgentBadge::Done => crate::i18n::tr(
                                        ui.ctx(),
                                        "Agent finished — result unread",
                                        "Agent 已完成 —— 结果未查看",
                                    ),
                                    AgentBadge::Error => crate::i18n::tr(
                                        ui.ctx(),
                                        "Agent failed",
                                        "Agent 运行失败",
                                    ),
                                };
                                badge_resp.on_hover_text(badge_tip);
                                row_ui.add_space(theme.spacing_tab_dot_text());
                            }
                            let _ = dot_resp;
                            let status_text_color = if connected_sessions.contains(&session.id) {
                                theme.color_status_online_muted()
                            } else {
                                theme.color_status_offline_muted()
                            };
                            let status_px = theme.font_size_connection_meta();
                            let measured_status_w = row_ui.ctx().fonts_mut(|f| {
                                f.layout_no_wrap(
                                    status_text.clone(),
                                    egui::FontId::proportional(status_px),
                                    status_text_color,
                                )
                                .size()
                                .x
                            });
                            let gap = theme.spacing_sm().max(6.0);
                            let avail = row_ui.available_width();
                            // +1px：测宽与 Label 布局浮点偶有差，避免本可单行却被截成省略。
                            let status_w =
                                (measured_status_w + 1.0).min((avail - gap - 36.0).max(28.0));
                            let text_w = (avail - gap - status_w).max(0.0);
                            let text_h = row_ui.available_height();
                            let (text_rect, _) = row_ui.allocate_exact_size(
                                egui::vec2(text_w, text_h),
                                egui::Sense::hover(),
                            );
                            let mut text_ui =
                                row_ui.new_child(egui::UiBuilder::new().max_rect(text_rect).layout(egui::Layout::top_down(egui::Align::Min)));
                            text_ui.set_clip_rect(text_rect);
                            text_ui.spacing_mut().item_spacing.y = 0.0;
                            text_ui.set_width(text_w);
                            let name_color = if is_selected {
                                theme.text_primary()
                            } else {
                                theme.text_secondary()
                            };
                            // selectable 默认会给 Label click+drag，盖住整行 Sense::click，导致只能点到左缘色条。
                            text_ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&session.name)
                                        .size(theme.font_size_connection_name())
                                        .color(name_color),
                                )
                                .selectable(false)
                                .truncate()
                                .wrap(),
                            );
                            let host_line = if session.port != crate::core::session::DEFAULT_SSH_PORT {
                                format!("{}:{}", session.host, session.port)
                            } else {
                                session.host.clone()
                            };
                            // 视觉回退 #476：连接列表 host 行用普通字体句点绘制；host 字符串本身不变。
                            crate::ui::chrome::readable_host_line(
                                &mut text_ui,
                                &host_line,
                                theme.font_size_caption(),
                                theme.color_caption_text(),
                            );
                            row_ui.add_space(gap);
                            let (status_rect, _) = row_ui.allocate_exact_size(
                                egui::vec2(status_w, text_h),
                                egui::Sense::hover(),
                            );
                            let mut status_ui = row_ui.new_child(egui::UiBuilder::new().max_rect(
                                status_rect).layout(egui::Layout::right_to_left(egui::Align::Center)),
                            );
                            status_ui.set_clip_rect(status_rect);
                            // #385: egui/epaint 可在任意汉字后断行；`.truncate().wrap()` 后者覆盖前者，
                            // 窄栏或测宽浮点误差时会把「已连接 N 分钟」拆成「…分」/「钟」。
                            // 状态列只单行省略，永不拆出单独的「钟」「时」。
                            status_ui.add(
                                egui::Label::new(
                                    egui::RichText::new(status_text)
                                        .size(status_px)
                                        .color(status_text_color),
                                )
                                .selectable(false)
                                .truncate(),
                            );
                            
                            if response.clicked() {
                                selected_session_id = Some(session.id.clone());
                            }
                            
                            // 右键菜单
                            response.context_menu(|ui| {
                                crate::ui::chrome::apply_context_menu_style(ui, theme);
                                let ctx = ui.ctx().clone();
                                // 这里是"新开一个标签再连一次"，不是复制当前标签；
                                // 「复制标签」留给 workspace.rs 里标签自身的右键菜单。
                                let open_tab_label = if sessions_with_tabs.contains(&session.id) {
                                    crate::i18n::tr(&ctx, "Open in new tab", "在新标签打开")
                                } else {
                                    crate::i18n::tr(&ctx, "Open tab", "打开标签")
                                };
                                if crate::ui::chrome::popup_menu_button(
                                    ui,
                                    theme,
                                    open_tab_label,
                                )
                                .clicked()
                                {
                                    open_new_tab_session_id = Some(session.id.clone());
                                }
                                if crate::ui::chrome::popup_menu_button(
                                    ui,
                                    theme,
                                    crate::i18n::tr(&ctx, "Edit", "编辑"),
                                )
                                .clicked()
                                {
                                    edit_session_id = Some(session.id.clone());
                                }
                                if crate::ui::chrome::popup_menu_button(
                                    ui,
                                    theme,
                                    crate::i18n::tr(&ctx, "Delete", "删除"),
                                )
                                .clicked()
                                {
                                    delete_session_id = Some(session.id.clone());
                                }
                                if crate::ui::chrome::popup_menu_button(
                                    ui,
                                    theme,
                                    crate::i18n::tr(&ctx, "View logs…", "查看日志…"),
                                )
                                    .clicked()
                                {
                                    view_log_session_id = Some(session.id.clone());
                                }
                            });
                            ui.add_space(theme.spacing_list_item_gap());
                        }
                    }
                });
            },
        )
        .response;

        SidebarOutput {
            response,
            selected_session_id,
            delete_session_id,
            edit_session_id,
            open_new_tab_session_id,
            create_session_clicked,
            collapse_clicked,
            view_log_session_id,
            connect_team_server_key,
            local_shell_clicked,
        }
    }
}

