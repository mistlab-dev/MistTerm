use super::*;

/// 顶栏一级菜单按钮的唯一入口。
///
/// 命中框和文字都从同一个 egui 控件 rect 派生：`hit = response.rect`，文字左右各内缩
/// `spacing.button_padding.x`，没人再算第二份热区。相邻项不重叠、左右 padding 对称
/// 由下面的 `#[cfg(test)]` 在 headless 帧里断言（ppp 1.0/1.5/2.0 各跑一遍，
/// 与平台、缩放、显示器都无关），所以这类问题应该由 CI 拦，不靠截图量像素。
fn menu_bar_button<R>(
    ui: &mut egui::Ui,
    label: egui::RichText,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<Option<R>> {
    ui.menu_button(label, add_contents)
}

impl MistTermApp {
    pub(crate) fn show_application_menu_bar(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &crate::ui::theme::Theme,
        _frame: &mut eframe::Frame,
    ) {
        if self.uses_native_menu_bar() {
            return;
        }
        let label = |text: &str| {
            egui::RichText::new(text)
                .size(theme.font_size_menu_item())
                .color(theme.text_secondary())
        };
        let ssh_import_enabled = self.ssh_config_path.exists();
        let l = crate::i18n::menu::labels(crate::i18n::language(ctx));

        menu_bar_button(ui, label(l.terminal_menu), |ui| {
            crate::ui::chrome::apply_menu_popup_style(ui, theme);
            if crate::ui::chrome::popup_menu_button_accel(ui, theme, l.new_session, "n").clicked() {
                self.dialog_flags.new_session = true;
            }
            let new_tab_accel = crate::platform::new_tab_accel();
            if crate::ui::chrome::popup_menu_button_shortcut(
                ui,
                theme,
                l.new_tab,
                Some(&new_tab_accel),
            )
            .clicked()
            {
                self.open_new_tab_from_selection(ctx);
            }
            let local_shell_accel = crate::platform::local_shell_accel();
            if crate::ui::chrome::popup_menu_button_shortcut(
                ui,
                theme,
                l.local_shell,
                Some(&local_shell_accel),
            )
            .clicked()
            {
                self.open_local_shell_tab(ctx);
            }
            ui.separator();
            if crate::ui::chrome::popup_menu_button_accel_shift(
                ui,
                theme,
                l.split_horizontal,
                "d",
            )
            .clicked()
            {
                if let Some(idx) = self.active_tab {
                    self.split_tab_at(ctx, idx, crate::ui::tab_pane::TabLayout::SplitHorizontal);
                }
            }
            if crate::ui::chrome::popup_menu_button_accel_shift(ui, theme, l.split_vertical, "u")
                .clicked()
            {
                if let Some(idx) = self.active_tab {
                    self.split_tab_at(ctx, idx, crate::ui::tab_pane::TabLayout::SplitVertical);
                }
            }
            let broadcast_on = self
                .active_tab
                .and_then(|idx| self.tabs.get(idx))
                .is_some_and(|t| t.broadcast_input);
            let broadcast_label = if broadcast_on {
                format!("✓ {}", l.broadcast_input)
            } else {
                l.broadcast_input.to_string()
            };
            if crate::ui::chrome::popup_menu_button_accel_shift(ui, theme, &broadcast_label, "b")
                .clicked()
            {
                self.toggle_broadcast_input(ctx);
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.merge_split).clicked() {
                self.merge_active_split(ctx);
            }
            // session-import 模块 gating（#122）：关闭后导入入口不可用；已导入会话数据不受影响。
            let session_import_enabled = crate::modules::session_import::SessionImportModule::import_enabled(&self.module_registry);
            if crate::ui::chrome::popup_menu_button_enabled(
                ui,
                theme,
                l.import_ssh,
                ssh_import_enabled && session_import_enabled,
            )
            .clicked()
            {
                self.open_ssh_import_dialog(ctx);
            }
            if crate::ui::chrome::popup_menu_button_enabled(
                ui,
                theme,
                &format!("{}…", l.import_foreign),
                session_import_enabled,
            )
            .clicked()
            {
                self.open_foreign_import_dialog();
            }
            ui.separator();
            let close_tab_accel = crate::platform::close_tab_accel();
            if crate::ui::chrome::popup_menu_button_shortcut(
                ui,
                theme,
                l.close_tab,
                Some(&close_tab_accel),
            )
            .clicked()
            {
                self.request_close_active_tab();
            }
            ui.separator();
            if crate::ui::chrome::popup_menu_button(ui, theme, l.disconnect).clicked() {
                self.disconnect_ssh_keep_buffer_active(ctx);
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.reconnect).clicked() {
                self.reconnect_active_tab(ctx);
            }
            ui.separator();
            if crate::ui::chrome::popup_menu_button(ui, theme, l.batch_exec).clicked() {
                self.menu_open_batch_exec(ctx);
            }
            ui.separator();
            if crate::ui::chrome::popup_menu_button(ui, theme, crate::i18n::tr(ctx, "Quit", "退出"))
                .clicked()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
        menu_bar_button(ui, label(l.edit_menu), |ui| {
            crate::ui::chrome::apply_menu_popup_style(ui, theme);
            let copy_accel = crate::platform::terminal_copy_accel();
            if crate::ui::chrome::popup_menu_button_shortcut(ui, theme, l.copy, Some(&copy_accel))
                .clicked()
            {
                self.menu_copy_for_context(ctx);
            }
            let paste_accel = crate::platform::terminal_paste_accel();
            if crate::ui::chrome::popup_menu_button_shortcut(ui, theme, l.paste, Some(&paste_accel))
                .clicked()
            {
                self.menu_paste_for_context(ctx);
            }
            if crate::ui::chrome::popup_menu_button_accel_shift(ui, theme, l.select_all, "a").clicked()
            {
                self.menu_select_all_for_context(ctx);
            }
            ui.separator();
            if crate::ui::chrome::popup_menu_button_accel(ui, theme, l.find_in_terminal, "f").clicked()
            {
                self.toggle_terminal_search();
            }
            ui.separator();
            let prefs_accel = crate::platform::accel_literal(",");
            if crate::ui::chrome::popup_menu_button_shortcut(
                ui,
                theme,
                l.preferences,
                Some(&prefs_accel),
            )
            .clicked()
            {
                self.open_preferences_dialog();
                ui.close();
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.ai_settings).clicked() {
                self.dialog_flags.ai_settings = true;
            }
        });
        menu_bar_button(ui, label(l.view_menu), |ui| {
            crate::ui::chrome::apply_menu_popup_style(ui, theme);
            if crate::ui::chrome::popup_menu_button(
                ui,
                theme,
                &format!(
                    "{} · {}",
                    if self.activity_rail_collapsed {
                        l.show_activity_rail
                    } else {
                        l.hide_activity_rail
                    },
                    crate::platform::accel("B"),
                ),
            )
            .clicked()
            {
                self.toggle_activity_rail();
            }
            if crate::ui::chrome::popup_menu_button(
                ui,
                theme,
                if self.sidebar_collapsed {
                    l.expand_sidebar
                } else {
                    l.collapse_sidebar
                },
            )
            .clicked()
            {
                self.sidebar_collapsed = !self.sidebar_collapsed;
                self.sidebar_user_dismissed_responsive = self.sidebar_collapsed;
            }
            let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            if crate::ui::chrome::popup_menu_button(
                ui,
                theme,
                if maximized {
                    l.restore_window
                } else {
                    l.maximize_window
                },
            )
            .clicked()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
            }
            ui.separator();
            if crate::ui::chrome::popup_menu_button(ui, theme, l.sftp_panel).clicked() {
                self.toggle_sftp_panel(ctx);
            }
            if crate::ui::chrome::menu_toggle_item(
                ui,
                theme,
                self.show_port_forward_panel,
                l.port_forward_panel,
            )
            .clicked()
            {
                self.toggle_port_forward_panel(ctx);
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.fragment_panel).clicked() {
                self.toggle_fragment_sidebar(ctx);
            }
            if crate::ui::chrome::menu_toggle_item(
                ui,
                theme,
                self.show_monitor_panel,
                l.monitor_panel,
            )
            .clicked()
            {
                self.toggle_monitor_panel(ctx);
            }
            if crate::ui::chrome::popup_menu_button_accel_shift(ui, theme, l.ai_panel, "i")
                .clicked()
            {
                self.toggle_ai_panel(ctx);
            }
            ui.separator();
            ui.menu_button(label(l.theme_menu), |ui| {
                crate::ui::chrome::apply_menu_popup_style(ui, theme);
                let current_idx = self.theme_manager.current;
                let theme_labels: Vec<String> = self
                    .theme_manager
                    .list_themes()
                    .iter()
                    .map(|t| crate::i18n::theme_display_name(ctx, &t.name).into_owned())
                    .collect();
                for (i, label) in theme_labels.iter().enumerate() {
                    let selected = i == current_idx;
                    if crate::ui::chrome::menu_theme_item(ui, theme, selected, label).clicked() {
                        self.theme_manager.set_theme_index(i);
                        self.theme_manager.save();
                        self.invalidate_terminals_after_theme_change(ui.ctx());
                    }
                }
            });
        });
        // 工具四段（#198）：片段与发送 / 历史 / 规则 / 账号与数据；偏好不进工具。
        menu_bar_button(ui, label(l.tools_menu), |ui| {
            crate::ui::chrome::apply_menu_popup_style(ui, theme);
            // 1. 片段与发送
            if crate::ui::chrome::popup_menu_button(ui, theme, l.fragment_library).clicked() {
                self.open_snippet_library_dialog();
                ui.close();
            }
            if crate::ui::chrome::popup_menu_button_accel_shift(ui, theme, l.quick_fragments, "j")
                .clicked()
            {
                self.fragment_state.quick_selector.open = true;
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.send_sequences).clicked() {
                self.fragment_state.send_sequence_dialog.open_manager(&self.fragment_state.send_sequences);
            }
            ui.separator();
            // 2. 历史
            if crate::ui::chrome::popup_menu_button_shortcut(
                ui,
                theme,
                l.command_history,
                Some(crate::platform::terminal_history_accel()),
            )
            .clicked()
            {
                self.menu_open_command_history(ctx);
            }
            if crate::ui::chrome::popup_menu_button_accel_shift(ui, theme, l.paste_history, "P")
                .clicked()
            {
                self.menu_open_paste_history(ctx);
            }
            ui.separator();
            // 3. 规则与检查
            if crate::ui::chrome::popup_menu_button(ui, theme, l.rule_manager).clicked() {
                self.open_rule_manager_dialog();
                ui.close();
            }
            ui.separator();
            // 4. 账号与数据
            if crate::ui::chrome::popup_menu_button(ui, theme, l.credentials).clicked() {
                if self.ensure_right_dock_allowed_or_warn(ctx) {
                    self.open_right_dock_panel(ActiveRightDock::Credential);
                }
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.session_logs).clicked() {
                self.menu_open_session_log_browser(ctx);
            }
        });
        menu_bar_button(ui, label(l.team_menu), |ui| {
            crate::ui::chrome::apply_menu_popup_style(ui, theme);
            if crate::ui::chrome::popup_menu_button(ui, theme, l.team_sign_in).clicked() {
                self.open_preferences_team_sync(ctx);
                ui.close();
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.team_members).clicked() {
                self.team_members_dialog.open(&mut self.team_service);
            }
            ui.separator();
            if crate::ui::chrome::popup_menu_button(ui, theme, l.cloud_sync).clicked() {
                // #282：与偏好设置「团队与同步 → 打开同步面板」共用同一入口。
                self.open_cloud_sync_panel(ctx);
                ui.close();
            }
        });
        menu_bar_button(ui, label(l.help_menu), |ui| {
            crate::ui::chrome::apply_menu_popup_style(ui, theme);
            if crate::ui::chrome::popup_menu_button(
                ui,
                theme,
                crate::i18n::tr(ctx, "Getting started", "新人上手"),
            )
            .clicked()
            {
                self.help_docs_dialog.open_page(HelpPage::Onboarding);
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.help_guide).clicked() {
                self.help_docs_dialog.open_page(HelpPage::QuickStart);
            }
            if crate::ui::chrome::popup_menu_button(
                ui,
                theme,
                crate::i18n::tr(ctx, "Feature guide", "功能指南"),
            )
            .clicked()
            {
                self.help_docs_dialog.open_page(HelpPage::Features);
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.help_shortcuts).clicked() {
                self.help_docs_dialog.open_page(HelpPage::Shortcuts);
            }
            ui.separator();
            if crate::ui::chrome::popup_menu_button(ui, theme, l.help_online_docs).clicked() {
                if !crate::platform::open_url(crate::platform::DOCS_INDEX_URL) {
                    self.notify_auto(
                        crate::i18n::tr(ctx, "Failed to open browser", "无法打开浏览器")
                            .to_string(),
                    );
                }
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.ask_knowledge).clicked() {
                self.open_ask_knowledge_dialog();
            }
            ui.separator();
            if crate::ui::chrome::popup_menu_button(ui, theme, l.help_report_issue).clicked() {
                self.open_report_issue(ctx);
            }
            ui.menu_button(
                l.diagnostics,
                |ui| {
                    crate::ui::chrome::apply_menu_popup_style(ui, theme);
                    if crate::ui::chrome::popup_menu_button(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Open crash reports folder", "打开崩溃报告目录"),
                    )
                    .clicked()
                    {
                        self.open_crash_report_folder(ctx);
                    }
                    if crate::ui::chrome::popup_menu_button(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Open hang reports folder", "打开卡顿报告目录"),
                    )
                    .clicked()
                    {
                        self.open_hang_report_folder(ctx);
                    }
                },
            );
            ui.menu_button(
                crate::i18n::tr(ctx, "Advanced", "高级功能"),
                |ui| {
                    crate::ui::chrome::apply_menu_popup_style(ui, theme);
                    if crate::ui::chrome::popup_menu_button(ui, theme, l.audit_timeline).clicked() {
                        self.open_audit_timeline_dialog();
                    }
                    if crate::ui::chrome::popup_menu_button(ui, theme, l.install_audit_agent)
                        .clicked()
                    {
                        self.open_agent_install_dialog();
                    }
                    ui.separator();
                    ui.separator();
                    if crate::ui::chrome::popup_menu_button(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Open crash reports folder", "打开崩溃报告目录"),
                    )
                    .clicked()
                    {
                        self.open_crash_report_folder(ctx);
                    }
                    ui.menu_button(
                        crate::i18n::tr(ctx, "Freeze diagnostics", "卡顿诊断"),
                        |ui| {
                            crate::ui::chrome::apply_menu_popup_style(ui, theme);
                            if crate::ui::chrome::popup_menu_button(
                                ui,
                                theme,
                                crate::i18n::tr(ctx, "Open diagnostics folder", "打开诊断目录"),
                            )
                            .clicked()
                            {
                                self.open_hang_report_folder(ctx);
                            }
                            if crate::ui::chrome::popup_menu_button(
                                ui,
                                theme,
                                crate::i18n::tr(ctx, "Copy recent summary", "复制最近摘要"),
                            )
                            .clicked()
                            {
                                self.copy_recent_hang_report_summary(ctx);
                            }
                            if crate::ui::chrome::popup_menu_button(
                                ui,
                                theme,
                                crate::i18n::tr(ctx, "Report with summary", "带摘要提交 Issue"),
                            )
                            .clicked()
                            {
                                self.open_issue_with_recent_hang_summary(ctx);
                            }
                        },
                    );
                },
            );
            ui.separator();
            let update_label = self.update_menu_label(ctx);
            if crate::ui::chrome::popup_menu_button(ui, theme, &update_label).clicked() {
                self.update_check_now(ctx);
            }
            if crate::ui::chrome::popup_menu_button(ui, theme, l.help_about).clicked() {
                self.dialog_flags.about = true;
            }
        });
    }
}

/// 顶栏菜单命中区的回归测试：在 headless 帧里跑，不需要 GPU、显示器或真机。
///
/// 判据是「布局结果本身就是命中区」，所以断言只看几何关系，不看像素截图：
/// 1. 每项命中框宽 = 文字宽 + 左右各一个 `button_padding`（对称，没人在外层叠偏移）；
/// 2. 相邻项命中框不重叠（重叠才会「点 A 弹 B」）；
/// 3. 以上在 ppp = 1.0 / 1.25 / 1.5 / 2.0 都成立，且逻辑点坐标不随缩放漂移；
/// 4. 点任一项的文字中心，只有这一项被判定为 clicked。
#[cfg(test)]
mod tests {
    use super::*;

    const TITLES: [&str; 6] = ["Terminal", "Edit", "View", "Tools", "Team", "Help"];
    const LABEL_PX: f32 = 13.0;

    fn raw_input(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1280.0, 720.0),
            )),
            events,
            ..Default::default()
        }
    }

    /// 渲染跟线上同款的一排顶栏菜单，返回（命中框、文字宽、clicked、水平 padding）。
    fn menu_frame(
        ctx: &egui::Context,
        raw: egui::RawInput,
    ) -> (Vec<egui::Rect>, Vec<f32>, Vec<bool>, f32) {
        let mut rects = Vec::new();
        let mut text_w = Vec::new();
        let mut clicked = Vec::new();
        let mut pad_x = 0.0;
        let mut out = ctx.run_pass(raw, |ctx| {
            egui::Area::new(egui::Id::new("menu-bar-hit-test"))
                .fixed_pos(egui::pos2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.set_min_width(640.0);
                    egui::menu::MenuBar::new().ui(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        pad_x = ui.spacing().button_padding.x;
                        for title in TITLES {
                            let item =
                                menu_bar_button(ui, egui::RichText::new(title).size(LABEL_PX), |_ui| {});
                            rects.push(item.response.rect);
                            clicked.push(item.response.clicked());
                            text_w.push(ui.ctx().fonts_mut(|f| {
                                f.layout_no_wrap(
                                    title.to_owned(),
                                    egui::FontId::proportional(LABEL_PX),
                                    egui::Color32::WHITE,
                                )
                                .size()
                                .x
                            }));
                        }
                    });
                });
        });
        out.textures_delta.clear();
        (rects, text_w, clicked, pad_x)
    }

    #[test]
    fn top_menu_hit_rects_are_symmetric_and_non_overlapping() {
        let mut baseline: Option<Vec<egui::Rect>> = None;
        for ppp in [1.0f32, 1.25, 1.5, 2.0] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(ppp);
            // 首帧让字体与 style 就绪，第二帧量几何。
            let _ = menu_frame(&ctx, raw_input(vec![]));
            let (rects, text_w, _clicked, pad_x) = menu_frame(&ctx, raw_input(vec![]));
            assert_eq!(rects.len(), TITLES.len(), "ppp={ppp} 菜单项数量不对");
            assert!(pad_x > 0.0, "ppp={ppp} button_padding 异常: {pad_x}");

            for i in 0..rects.len() {
                let hit = rects[i];
                let want_w = text_w[i] + pad_x * 2.0;
                assert!(
                    (hit.width() - want_w).abs() <= 1.0,
                    "ppp={ppp} 「{}」命中框宽 {:.2} ≠ 文字宽 {:.2} + 2×pad {:.2}：左右不对称或叠加了额外偏移",
                    TITLES[i],
                    hit.width(),
                    text_w[i],
                    pad_x
                );
                assert!(hit.height() > 0.0, "ppp={ppp} 「{}」命中框高度为 0", TITLES[i]);
            }

            for i in 1..rects.len() {
                assert!(
                    rects[i - 1].max.x <= rects[i].min.x + 0.01,
                    "ppp={ppp} 「{}」与「{}」命中框重叠（{:.2} > {:.2}），会出现点 A 弹 B",
                    TITLES[i - 1],
                    TITLES[i],
                    rects[i - 1].max.x,
                    rects[i].min.x
                );
            }

            match &baseline {
                Some(base) => {
                    for i in 0..rects.len() {
                        assert!(
                            (rects[i].left() - base[i].left()).abs() <= 0.5,
                            "ppp={ppp} 「{}」命中框 x={:.2}，ppp=1.0 时是 {:.2}：命中判定不该随缩放漂移",
                            TITLES[i],
                            rects[i].left(),
                            base[i].left()
                        );
                    }
                }
                None => baseline = Some(rects),
            }
        }
    }

    #[test]
    fn clicking_a_menu_text_center_hits_only_that_item() {
        for target in 0..TITLES.len() {
            // 每轮一个新 ctx，避免上一轮的弹出菜单状态干扰。
            let ctx = egui::Context::default();
            let _ = menu_frame(&ctx, raw_input(vec![]));
            let (rects, _w, _c, _p) = menu_frame(&ctx, raw_input(vec![]));
            let pos = rects[target].center();

            let _ = menu_frame(&ctx, raw_input(vec![egui::Event::PointerMoved(pos)]));
            let _ = menu_frame(
                &ctx,
                raw_input(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                }]),
            );
            let (_r, _w2, clicked, _p2) = menu_frame(
                &ctx,
                raw_input(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::default(),
                }]),
            );

            let hit: Vec<usize> = clicked
                .iter()
                .enumerate()
                .filter(|(_, c)| **c)
                .map(|(i, _)| i)
                .collect();
            assert_eq!(
                hit,
                vec![target],
                "点「{}」文字中心，判定 clicked 的是 {:?}",
                TITLES[target],
                hit
            );
        }
    }
}
