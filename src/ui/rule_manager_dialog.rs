//! 规则管理模态（#185 / #186 / #187 / #215）。
//!
//! 主入口：工具 → 自动化规则…
//! 次入口：偏好 → 扩展模块 → 本行「管理规则…」。
//! 同窗三页：输出触发 / 可点击链接 / 本地命令检查。
//! #215：去中英混排、空状态可动手、首次一次性短提示。

use eframe::egui;

use crate::core::cmd_audit_personal::{CmdAuditPersonalStore, PersonalDraft, PersonalRuleError, MAX_PERSONAL_RULES};
use crate::modules::display_link::{
    check_link_pattern, LinkImportReport, LinkRuleDraft, LinkRuleError, DisplayLinkRule,
    DisplayLinkStore, ACTION_WHITELIST, MAX_RULES,
};
use crate::modules::output_trigger::{
    check_pattern, ImportReport, OutputTriggerRule, OutputTriggerStore, RuleDraft, RuleError,
    TriggerAction, TriggerSeverity,
};
use crate::ui::theme::Theme;

/// 规则管理里的页。新增页时在这里加一项，不要另开 Dock。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleManagerTab {
    OutputTrigger,
    DisplayLink,
    CommandChecks,
}

pub struct RuleManagerDialog {
    pub open: bool,
    close_preferences: bool,
    tab: RuleManagerTab,
    selected_id: Option<String>,
    creating: bool,
    pattern: String,
    severity: TriggerSeverity,
    action: TriggerAction,
    priority: u32,
    enabled: bool,
    error: String,
    status: String,
    confirm_reset: bool,
    // --- 可点击链接（#186）独立表单态，与输出触发互不串 ---
    link_selected_id: Option<String>,
    link_creating: bool,
    link_pattern: String,
    link_category: String,
    link_action: String,
    link_priority: u32,
    link_enabled: bool,
    // --- 本地命令检查（#187）独立表单态 ---
    cmd_selected_id: Option<String>,
    cmd_creating: bool,
    cmd_name: String,
    cmd_pattern: String,
    cmd_match_type: String,
    cmd_action: String,
    cmd_description: String,
    cmd_priority: i32,
    cmd_enabled: bool,
    cmd_personal_enabled: bool,
    /// #283 输出触发页：简单模式（关键词列表）还是高级模式（正则）。
    ot_simple_mode: bool,
    ot_keywords: String,
    /// #283 可点击链接页：同上。
    link_simple_mode: bool,
    link_keywords: String,
}

impl Default for RuleManagerDialog {
    fn default() -> Self {
        Self {
            open: false,
            close_preferences: false,
            tab: RuleManagerTab::OutputTrigger,
            selected_id: None,
            creating: false,
            pattern: String::new(),
            severity: TriggerSeverity::Info,
            action: TriggerAction::Notify,
            priority: 100,
            enabled: true,
            error: String::new(),
            status: String::new(),
            confirm_reset: false,
            link_selected_id: None,
            link_creating: false,
            link_pattern: String::new(),
            link_category: "path".to_string(),
            link_action: "sftp-open".to_string(),
            link_priority: 100,
            link_enabled: true,
            cmd_selected_id: None,
            cmd_creating: false,
            cmd_name: String::new(),
            cmd_pattern: String::new(),
            cmd_match_type: "regex".to_string(),
            cmd_action: "confirm".to_string(),
            cmd_description: String::new(),
            cmd_priority: 100,
            cmd_enabled: true,
            cmd_personal_enabled: false,
            ot_simple_mode: true,
            ot_keywords: String::new(),
            link_simple_mode: true,
            link_keywords: String::new(),
        }
    }
}

impl RuleManagerDialog {
    pub fn open_output_trigger(&mut self, store: &OutputTriggerStore) {
        self.open = true;
        self.tab = RuleManagerTab::OutputTrigger;
        self.error.clear();
        self.confirm_reset = false;
        self.ensure_selection(store);
    }

    /// 次入口（偏好 → 扩展模块 → 管理规则…）或切 Tab 用：落到可点击链接页。
    pub fn open_display_link(&mut self, store: &DisplayLinkStore) {
        self.open = true;
        self.tab = RuleManagerTab::DisplayLink;
        self.error.clear();
        self.confirm_reset = false;
        self.ensure_link_selection(store);
    }

    /// 从偏好里打开时关掉偏好，避免两个模态叠在一起。
    pub fn open_from_preferences(&mut self, store: &OutputTriggerStore) {
        self.open_output_trigger(store);
        self.close_preferences = true;
    }

    /// 偏好 → 扩展模块 → 可点击链接行「管理规则…」。
    pub fn open_display_link_from_preferences(&mut self, store: &DisplayLinkStore) {
        self.open_display_link(store);
        self.close_preferences = true;
    }

    /// 主/次入口落到「本地命令检查」Tab（#187）。
    pub fn open_command_checks(&mut self, personal: &CmdAuditPersonalStore) {
        self.open = true;
        self.tab = RuleManagerTab::CommandChecks;
        self.error.clear();
        self.confirm_reset = false;
        self.cmd_personal_enabled = personal.personal_enabled();
        self.ensure_cmd_selection(personal);
    }

    /// 偏好 → 扩展模块 → 本地命令检查行「管理规则…」。
    pub fn open_command_checks_from_preferences(&mut self, personal: &CmdAuditPersonalStore) {
        self.open_command_checks(personal);
        self.close_preferences = true;
    }

    pub fn take_close_preferences(&mut self) -> bool {
        let close = self.close_preferences;
        self.close_preferences = false;
        close
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        store: &OutputTriggerStore,
        link_store: &DisplayLinkStore,
        cmd_personal: &CmdAuditPersonalStore,
        cmd_engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
        module_enabled: bool,
        link_module_enabled: bool,
        cmd_module_enabled: bool,
        cmd_module_registry: Option<&std::sync::Arc<crate::capability::ModuleRegistry>>,
        app_settings: &mut crate::core::app_settings::AppSettings,
    ) {
        if !self.open {
            return;
        }
        match self.tab {
            RuleManagerTab::OutputTrigger => self.ensure_selection(store),
            RuleManagerTab::DisplayLink => self.ensure_link_selection(link_store),
            RuleManagerTab::CommandChecks => self.ensure_cmd_selection(cmd_personal),
        }
        let mut keep_open = self.open;
        let mut should_close = false;
        // #346：避开自绘顶栏菜单，避免压住「终端/编辑/…」半截字。
        let (modal_sz, modal_pos) = crate::ui::layout_util::modal_manager_size_and_pos(
            ctx,
            theme,
            egui::vec2(860.0, 620.0),
        );
        crate::ui::chrome::modal_window("rule_manager_dialog", theme, ctx)
            .constrain_to(crate::ui::layout_util::modal_safe_constrain_rect(ctx, theme))
            .open(&mut keep_open)
            .default_pos(modal_pos)
            .movable(true)
            .resizable(false)
            .fixed_size(modal_sz)
            .show(ctx, |ui| {
                crate::ui::chrome::modal_content_frame(theme).show(ui, |ui| {
                    crate::ui::layout_util::with_split_pane_field_text_pad(ui, |ui| {
                    if crate::ui::chrome::modal_header_with_help(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Automation Rules", "自动化规则"),
                        crate::i18n::tr(
                            ctx,
                            "Automation rules react when a command is about to run or when output matches. Personal rules are editable; Built-in and Team rules are read-only. Turn the module on in Preferences for rules to run.",
                            "自动化规则在命令发出前或输出出现时自动处理。个人规则可编辑；内置规则、团队规则只读。规则要在偏好里打开对应模块后才会生效。",
                        ),
                    ) {
                        should_close = true;
                    }
                    ui.label(
                        egui::RichText::new(crate::i18n::tr(
                            ctx,
                            "Match terminal output or commands about to run, then notify, block, or ask for confirmation.",
                            "匹配终端输出或将执行的命令，按规则提示、拦截或要求确认。",
                        ))
                        .size(theme.font_size_caption())
                        .color(theme.text_tertiary()),
                    );
                    ui.add_space(theme.spacing_xs());
                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(
                                self.tab == RuleManagerTab::OutputTrigger,
                                crate::i18n::tr(ctx, "Output triggers", "输出触发"),
                            )
                            .clicked()
                        {
                            self.tab = RuleManagerTab::OutputTrigger;
                            self.ensure_selection(store);
                        }
                        if ui
                            .selectable_label(
                                self.tab == RuleManagerTab::DisplayLink,
                                crate::i18n::tr(ctx, "Clickable links", "可点击链接"),
                            )
                            .clicked()
                        {
                            self.tab = RuleManagerTab::DisplayLink;
                            self.ensure_link_selection(link_store);
                        }
                        if ui
                            .selectable_label(
                                self.tab == RuleManagerTab::CommandChecks,
                                crate::i18n::tr(ctx, "Local command check", "本地命令检查"),
                            )
                            .clicked()
                        {
                            self.tab = RuleManagerTab::CommandChecks;
                            self.ensure_cmd_selection(cmd_personal);
                        }
                    });
                    let tab_blurb = match self.tab {
                        RuleManagerTab::OutputTrigger => crate::i18n::tr(
                            ctx,
                            "When output matches a rule, notify or handle it.",
                            "当终端输出命中规则时，按动作提示或处理。",
                        ),
                        RuleManagerTab::DisplayLink => crate::i18n::tr(
                            ctx,
                            "Turn paths, IPs, URLs in output into clickable links.",
                            "把输出里的路径、IP、URL 等变成可点击链接。",
                        ),
                        RuleManagerTab::CommandChecks => crate::i18n::tr(
                            ctx,
                            "Check commands before they are sent; apply the action on match.",
                            "命令真正发出前先检查；命中后按动作处理。",
                        ),
                    };
                    ui.label(
                        egui::RichText::new(tab_blurb)
                            .size(theme.font_size_caption())
                            .color(theme.text_tertiary()),
                    );
                    // #283 的首次说明横幅已收进标题行「?」：只读说明不再占正文版面。
                    ui.separator();
                    match self.tab {
                        RuleManagerTab::OutputTrigger => {
                            self.paint_output_trigger(ui, theme, ctx, store, module_enabled);
                        }
                        RuleManagerTab::DisplayLink => {
                            self.paint_display_link(ui, theme, ctx, link_store, link_module_enabled);
                        }
                        RuleManagerTab::CommandChecks => {
                            self.paint_command_checks(ui, theme, ctx, cmd_personal, cmd_engine, cmd_module_enabled, cmd_module_registry, app_settings);
                        }
                    }
                    });
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            should_close = true;
        }
        self.open = keep_open && !should_close;
    }

    fn ensure_selection(&mut self, store: &OutputTriggerStore) {
        if self.creating {
            return;
        }
        let rules = store.rules();
        let selected_ok = self
            .selected_id
            .as_ref()
            .is_some_and(|id| rules.iter().any(|rule| &rule.id == id));
        if selected_ok {
            return;
        }
        if let Some(first) = rules.first() {
            self.load_rule(first);
        } else {
            self.clear_form();
        }
    }

    fn paint_output_trigger(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        store: &OutputTriggerStore,
        module_enabled: bool,
    ) {
        if !module_enabled {
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    ctx,
                    "This module is off (Preferences or an advanced override). You can still edit rules; they apply only after you turn the module on.",
                    "此模块当前已关闭（偏好或高级覆盖）。规则仍可编辑；打开模块后才会生效。",
                ))
                .size(theme.font_size_caption())
                .color(theme.accent_color()),
            );
            ui.add_space(theme.spacing_xs());
        }
        let source = if store.customized() {
            crate::i18n::tr(
                ctx,
                "Using your saved rules. Changes apply on the next output line. No restart.",
                "正在使用已保存的规则。改完后下一行输出立即生效，不用重启。",
            )
        } else {
            crate::i18n::tr(
                ctx,
                "Built-in rules are in effect until you edit them. Changes apply on the next output line. No restart.",
                "尚未自定义，正在使用内置规则。改完后下一行输出立即生效，不用重启。",
            )
        };
        ui.label(
            egui::RichText::new(source)
                .size(theme.font_size_caption())
                .color(theme.text_tertiary()),
        );
        ui.add_space(theme.spacing_sm());
        // #555：说明文字和下方分栏之间同样留 16px 空隙，不再贴死。
        let body_h = (ui.available_height() - 72.0).max(200.0);
        crate::ui::chrome::show_split_manager_row_gap_below_toolbar(ui, theme, |ui| {
            let content_w = ui.available_width();
            ui.set_min_width(content_w);
            let list_w = content_w * 0.32;
            let cols = crate::ui::chrome::SplitManagerColumns::begin(ui, theme, list_w, body_h);
            cols.show_left(ui, |ui| self.paint_list(ui, theme, ctx, store, ui.available_width()));
            cols.show_right(ui, |ui| self.paint_editor(ui, theme, ctx, store, ui.available_width()));
        });
        if !self.error.is_empty() {
            ui.add_space(theme.spacing_sm());
            ui.label(
                egui::RichText::new(&self.error)
                    .size(theme.font_size_caption())
                    .color(theme.color_danger_emphasis()),
            );
        } else if !self.status.is_empty() {
            ui.add_space(theme.spacing_sm());
            ui.label(
                egui::RichText::new(&self.status)
                    .size(theme.font_size_caption())
                    .color(theme.text_secondary()),
            );
        }
        ui.add_space(theme.spacing_sm());
        self.paint_footer(ui, theme, ctx, store);
    }

    fn paint_list(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        store: &OutputTriggerStore,
        width: f32,
    ) {
        ui.vertical(|ui| {
            ui.set_width(width.max(200.0));
            ui.horizontal(|ui| {
                if crate::ui::chrome::panel_header_new_button_with_label(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "New rule", "新建规则"),
                )
                .clicked()
                {
                    self.clear_form();
                    self.confirm_reset = false;
                }
                ui.label(
                    egui::RichText::new(rule_count_label(ctx, store.rules().len(), MAX_RULES))
                        .size(theme.font_size_caption())
                        .color(theme.text_tertiary()),
                );
            });
            ui.add_space(theme.spacing_xs());
            let mut rules = store.rules();
            rules.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.id.cmp(&b.id)));
            let mut toggles: Vec<(String, bool)> = Vec::new();
            let mut pick: Option<String> = None;
            egui::ScrollArea::vertical()
                .id_salt("output_trigger_rule_list")
                .max_height(340.0)
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    if rules.is_empty() {
                        ui.label(
                            egui::RichText::new(crate::i18n::tr(
                                ctx,
                                "No personal rules yet. Create one to confirm, block, or notify when something matches.",
                                "还没有个人规则。新建一条，在匹配到危险命令或目标输出时按你的动作处理。",
                            ))
                            .size(theme.font_size_caption())
                            .color(theme.text_tertiary()),
                        );
                        ui.add_space(theme.spacing_xs());
                        if crate::ui::chrome::panel_action_primary_button(
                            ui,
                            theme,
                            crate::i18n::tr(ctx, "+ New rule", "+ 新建规则"),
                        )
                        .clicked()
                        {
                            self.clear_form();
                            self.confirm_reset = false;
                        }
                        return;
                    }
                    for rule in &rules {
                        ui.horizontal(|ui| {
                            let mut on = rule.enabled;
                            if crate::ui::chrome::form_checkbox_with_id(
                                ui,
                                theme,
                                ("rule_list_enabled", rule.id.as_str()),
                                &mut on,
                                "",
                            )
                            .on_hover_text(crate::i18n::tr(
                                ctx,
                                "Enable or disable this rule",
                                "启用或停用这条规则",
                            ))
                            .changed()
                            {
                                toggles.push((rule.id.clone(), on));
                            }
                            let selected = self.selected_id.as_deref() == Some(rule.id.as_str())
                                && !self.creating;
                            let label = rule_list_label(ctx, rule);
                            let mut text = egui::RichText::new(label);
                            if !rule.enabled || rule.pattern_error.is_some() {
                                text = text.color(theme.text_tertiary());
                            }
                            if ui.selectable_label(selected, text).clicked() {
                                pick = Some(rule.id.clone());
                            }
                        });
                        if rule.pattern_error.is_some() {
                            ui.label(
                                egui::RichText::new(crate::i18n::tr(
                                    ctx,
                                    "Invalid regular expression. This rule will not match.",
                                    "正则无效，这条规则不会命中。",
                                ))
                                .size(theme.font_size_caption())
                                .color(theme.color_danger_emphasis()),
                            );
                        }
                    }
                });
            for (id, enabled) in toggles {
                self.confirm_reset = false;
                if let Err(err) = store.set_enabled(&id, enabled) {
                    self.set_error(explain_rule_error(ctx, &err));
                } else if let Some(err) = store.last_save_error() {
                    self.set_error(save_failed(ctx, &err));
                } else {
                    self.set_status(crate::i18n::tr(
                        ctx,
                        "Saved. Takes effect on the next output line.",
                        "已保存，下一行输出立即生效。",
                    ));
                    if self.selected_id.as_deref() == Some(id.as_str()) {
                        self.enabled = enabled;
                    }
                }
            }
            if let Some(id) = pick {
                if let Some(rule) = store.rules().into_iter().find(|rule| rule.id == id) {
                    self.load_rule(&rule);
                    self.confirm_reset = false;
                }
            }
        });
    }

    fn paint_editor(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        store: &OutputTriggerStore,
        width: f32,
    ) {
        // #551：编辑区内容（含「保存 / 删除 / 复制并编辑为个人规则」）在默认窗口
        // 高度下可能超过分栏高度；用滚动而不是截断，且不冲掉 #536/#540 的 16px 内边。
        ui.vertical(|ui| {
            let width = width.max(280.0);
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .id_salt("output_trigger_rule_editor")
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    ui.set_width(width);
                    self.paint_editor_inner(ui, theme, ctx, store, width);
                });
        });
    }

    fn paint_editor_inner(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        store: &OutputTriggerStore,
        width: f32,
    ) {
        ui.vertical(|ui| {
            let width = width.max(280.0);
            ui.set_width(width);
            // #540：栏内已有 16px 上内边，这里不再额外加 2px。
            let mut enabled = self.enabled;
            if crate::ui::chrome::form_checkbox(
                ui,
                theme,
                &mut enabled,
                crate::i18n::tr(ctx, "Enabled", "启用"),
            )
            .changed()
            {
                self.enabled = enabled;
                self.confirm_reset = false;
            }
            ui.add_space(theme.spacing_sm());
            paint_simple_mode_switch(
                ui,
                theme,
                ctx,
                "ot_simple_mode",
                &mut self.ot_simple_mode,
                &mut self.ot_keywords,
                &mut self.pattern,
            );
            ui.add_space(theme.spacing_xs());
            if self.ot_simple_mode {
                crate::ui::chrome::form_field_label(
                    ui,
                    theme,
                    crate::i18n::tr(
                        ctx,
                        "Keywords (comma or newline separated)",
                        "关键词（逗号或换行分隔）",
                    ),
                );
                crate::ui::chrome::form_multiline_field_with_hint(
                    ui,
                    theme,
                    egui::Id::unique("output_trigger_keywords"),
                    &mut self.ot_keywords,
                    crate::i18n::tr(ctx, "ERROR, failed, timeout", "ERROR, 失败，超时"),
                    width,
                    4,
                    false,
                );
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "Any keyword appearing in the output triggers this rule. No regular expression needed.",
                        "输出里出现任意一个关键词就会触发这条规则，不需要写正则。",
                    ))
                    .size(theme.font_size_caption())
                    .color(theme.text_tertiary()),
                );
            } else {
                crate::ui::chrome::form_field_label(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Pattern (regular expression)", "匹配模式（正则）"),
                );
                crate::ui::chrome::form_multiline_field_with_hint(
                    ui,
                    theme,
                    egui::Id::unique("output_trigger_pattern"),
                    &mut self.pattern,
                    crate::i18n::tr(ctx, "HELLO_MIST", "HELLO_MIST"),
                    width,
                    4,
                    false,
                );
                if let Some(message) = live_pattern_error(ctx, &self.pattern) {
                    ui.label(
                        egui::RichText::new(message)
                            .size(theme.font_size_caption())
                            .color(theme.color_danger_emphasis()),
                    );
                }
            }
            ui.add_space(theme.spacing_sm());
            let combo_w = (width * 0.48).clamp(140.0, 240.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    crate::ui::chrome::form_field_label(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Severity", "严重级别"),
                    );
                    let selected = severity_label(ctx, self.severity);
                    crate::ui::chrome::form_combo(
                        ui,
                        theme,
                        "output_trigger_severity",
                        selected,
                        combo_w,
                        |ui| {
                            for severity in [
                                TriggerSeverity::Error,
                                TriggerSeverity::Warn,
                                TriggerSeverity::Success,
                                TriggerSeverity::Info,
                            ] {
                                ui.selectable_value(
                                    &mut self.severity,
                                    severity,
                                    severity_label(ctx, severity),
                                );
                            }
                        },
                    );
                });
                ui.vertical(|ui| {
                    crate::ui::chrome::form_field_label(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Notify action", "通知动作"),
                    );
                    let selected = action_label(ctx, self.action);
                    crate::ui::chrome::form_combo(
                        ui,
                        theme,
                        "output_trigger_action",
                        selected,
                        combo_w,
                        |ui| {
                            ui.selectable_value(
                                &mut self.action,
                                TriggerAction::Notify,
                                action_label(ctx, TriggerAction::Notify),
                            );
                        },
                    );
                });
            });
            ui.add_space(theme.spacing_sm());
            crate::ui::chrome::form_control_row(ui, theme, |ui| {
                crate::ui::chrome::form_inline_label(
                    ui,
                    theme,
                    crate::i18n::tr(
                        ctx,
                        "Priority (lower number matches first)",
                        "优先级（数字越小越优先）",
                    ),
                );
                crate::ui::chrome::form_u32_stepper(
                    ui,
                    theme,
                    egui::Id::unique("output_trigger_priority"),
                    &mut self.priority,
                    0..=255,
                    1,
                );
            });
            ui.add_space(theme.spacing_sm());
            ui.horizontal(|ui| {
                if crate::ui::chrome::panel_action_primary_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Save", "保存"),
                )
                .clicked()
                {
                    self.save_editor(ctx, store);
                }
                if self.selected_id.is_some() && !self.creating {
                    if crate::ui::chrome::panel_action_button(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Delete", "删除"),
                    )
                    .clicked()
                    {
                        self.delete_selected(ctx, store);
                    }
                }
            });
            // #283：内置规则可复制内容新建个人规则，避免直接改内置条目。
            if !self.creating
                && self
                    .selected_id
                    .as_deref()
                    .is_some_and(|id| is_builtin_trigger_rule(id))
            {
                if crate::ui::chrome::panel_action_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Copy and edit as a new personal rule", "复制并编辑为个人规则"),
                )
                .on_hover_text(crate::i18n::tr(
                    ctx,
                    "Built-in rules are read-only conceptually. This loads a copy; saving creates a new personal rule.",
                    "内置规则不建议直接改。这里载入一份副本，保存后会新建一条个人规则。",
                ))
                .clicked()
                {
                    self.copy_trigger_as_new(ctx, store);
                }
            }
        });
    }

    fn paint_footer(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        store: &OutputTriggerStore,
    ) {
        let reset_label = if self.confirm_reset {
            crate::i18n::tr(
                ctx,
                "Click again to restore built-in rules",
                "再点一次，确认恢复内置规则",
            )
        } else {
            crate::i18n::tr(ctx, "Restore built-in rules", "恢复内置规则")
        };
        if crate::ui::chrome::panel_action_button(ui, theme, reset_label).clicked() {
            if self.confirm_reset {
                match store.reset_to_builtin() {
                    Ok(()) => {
                        self.creating = false;
                        self.selected_id = None;
                        self.ensure_selection(store);
                        self.confirm_reset = false;
                        self.set_status(crate::i18n::tr(
                            ctx,
                            "Built-in rules restored. Takes effect on the next output line.",
                            "已恢复内置规则，下一行输出立即生效。",
                        ));
                    }
                    Err(err) => self.set_error(save_failed(ctx, &err)),
                }
            } else {
                self.confirm_reset = true;
                self.status.clear();
                self.error.clear();
            }
        }
        ui.add_space(theme.spacing_sm());
        egui::CollapsingHeader::new(crate::i18n::tr(
            ctx,
            "How to see notifications",
            "怎样看到通知",
        ))
        .id_salt("output_trigger_toast_help")
        .default_open(true)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    ctx,
                    "Save a rule whose pattern is HELLO_MIST, severity Info, action Notify. In a connected terminal run: sleep 2; echo HELLO_MIST. Switch to another tab before it prints. The toast title is Output notice. The same rule will not toast again for 5 seconds. The tab you are looking at does not toast (same as the built-in rules).",
                    "保存一条模式为 HELLO_MIST，严重级别为「提示」，动作为「弹出通知」的规则。在已连接的终端执行 sleep 2; echo HELLO_MIST，打印前先切到另一个标签。通知标题是「输出提示」。同一条规则 5 秒内不会再弹。你正在看的标签不弹通知（和内置规则一样）。",
                ))
                .size(theme.font_size_caption())
                .color(theme.text_tertiary()),
            );
        });
        egui::CollapsingHeader::new(crate::i18n::tr(
            ctx,
            "Import / export rules (JSON)",
            "导入 / 导出规则文件（JSON）",
        ))
        .id_salt("output_trigger_import_export")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    ctx,
                    "Import replaces every current rule. Invalid patterns are kept but do not match. A broken file leaves the current rules untouched.",
                    "导入会替换当前全部规则。无效正则会留下但不会命中。文件损坏时不会改掉现有规则。",
                ))
                .size(theme.font_size_caption())
                .color(theme.text_tertiary()),
            );
            ui.add_space(theme.spacing_xs());
            ui.horizontal(|ui| {
                if crate::ui::chrome::panel_action_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Export JSON…", "导出 JSON…"),
                )
                .clicked()
                {
                    self.export_json(ctx, store);
                }
                if crate::ui::chrome::panel_action_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Import JSON…", "导入 JSON…"),
                )
                .clicked()
                {
                    self.import_json(ctx, store);
                }
            });
        });
    }

    fn save_editor(&mut self, ctx: &egui::Context, store: &OutputTriggerStore) {
        self.confirm_reset = false;
        // #283：简单模式把关键词列表转成「任一关键词出现即命中」的正则。
        let pattern = if self.ot_simple_mode {
            let converted = keywords_to_pattern(&self.ot_keywords);
            if converted.is_empty() {
                self.set_error(crate::i18n::tr(
                    ctx,
                    "Add at least one keyword. Nothing was saved.",
                    "请至少填写一个关键词。没有保存。",
                ));
                return;
            }
            converted
        } else {
            self.pattern.clone()
        };
        if let Err(err) = check_pattern(&pattern) {
            self.set_error(explain_rule_error(ctx, &err));
            return;
        }
        let draft = RuleDraft {
            id: if self.creating {
                None
            } else {
                self.selected_id.clone()
            },
            pattern,
            severity: self.severity,
            action: self.action,
            enabled: self.enabled,
            priority: self.priority.min(255) as u8,
        };
        match store.upsert(draft) {
            Ok(rule) => {
                if let Some(err) = store.last_save_error() {
                    self.load_rule(&rule);
                    self.set_error(save_failed(ctx, &err));
                    return;
                }
                self.load_rule(&rule);
                self.set_status(crate::i18n::tr(
                    ctx,
                    "Saved. Takes effect on the next output line.",
                    "已保存，下一行输出立即生效。",
                ));
            }
            Err(err) => self.set_error(explain_rule_error(ctx, &err)),
        }
    }

    fn delete_selected(&mut self, ctx: &egui::Context, store: &OutputTriggerStore) {
        self.confirm_reset = false;
        let Some(id) = self.selected_id.clone() else {
            return;
        };
        if !store.delete(&id) {
            self.set_error(explain_rule_error(ctx, &RuleError::NotFound));
            return;
        }
        if let Some(err) = store.last_save_error() {
            self.set_error(save_failed(ctx, &err));
        } else {
            self.set_status(crate::i18n::tr(
                ctx,
                "Deleted. Takes effect on the next output line.",
                "已删除，下一行输出立即生效。",
            ));
        }
        self.creating = false;
        self.selected_id = None;
        self.ensure_selection(store);
    }

    fn export_json(&mut self, ctx: &egui::Context, store: &OutputTriggerStore) {
        self.confirm_reset = false;
        let Some(dest) = crate::ui::file_dialog::FileDialog::new()
            .set_title(crate::i18n::tr(
                ctx,
                "Export output trigger rules",
                "导出输出触发规则",
            ))
            .add_filter("JSON", &["json"])
            .set_file_name("mistterm-output-trigger-rules.json")
            .save_file()
        else {
            return;
        };
        match std::fs::write(&dest, store.export_json()) {
            Ok(()) => self.set_status(match crate::i18n::language(ctx) {
                crate::i18n::UiLanguage::Zh => format!("已导出 {}", dest.display()),
                crate::i18n::UiLanguage::En => format!("Exported {}", dest.display()),
            }),
            Err(err) => self.set_error(format!(
                "{}{err}",
                crate::i18n::tr(ctx, "Export failed: ", "导出失败: ")
            )),
        }
    }

    fn import_json(&mut self, ctx: &egui::Context, store: &OutputTriggerStore) {
        self.confirm_reset = false;
        let Some(src) = crate::ui::file_dialog::FileDialog::new()
            .set_title(crate::i18n::tr(
                ctx,
                "Import output trigger rules",
                "导入输出触发规则",
            ))
            .add_filter("JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        let text = match std::fs::read_to_string(&src) {
            Ok(text) => text,
            Err(err) => {
                self.set_error(format!(
                    "{}{err}",
                    crate::i18n::tr(ctx, "Could not read file: ", "无法读取文件: ")
                ));
                return;
            }
        };
        match store.import_json(&text) {
            Ok(report) => {
                self.creating = false;
                self.selected_id = None;
                self.ensure_selection(store);
                if let Some(err) = store.last_save_error() {
                    self.set_error(save_failed(ctx, &err));
                } else {
                    self.set_status(import_status(ctx, &report));
                }
            }
            Err(err) => self.set_error(explain_rule_error(ctx, &err)),
        }
    }

    fn load_rule(&mut self, rule: &OutputTriggerRule) {
        self.creating = false;
        self.selected_id = Some(rule.id.clone());
        self.pattern = rule.pattern.clone();
        // #283：纯字面量并列的正则回填到简单模式，其余留在高级模式。
        match pattern_to_keywords(&rule.pattern) {
            Some(keywords) => {
                self.ot_simple_mode = true;
                self.ot_keywords = keywords;
            }
            None => {
                self.ot_simple_mode = false;
                self.ot_keywords.clear();
            }
        }
        self.severity = rule.severity;
        self.action = rule.action;
        self.priority = u32::from(rule.priority);
        self.enabled = rule.enabled;
    }

    fn clear_form(&mut self) {
        self.creating = true;
        self.selected_id = None;
        self.pattern.clear();
        self.ot_simple_mode = true;
        self.ot_keywords.clear();
        self.severity = TriggerSeverity::Info;
        self.action = TriggerAction::Notify;
        self.priority = 100;
        self.enabled = true;
        self.error.clear();
        self.status.clear();
    }

    /// #283：内置规则 → 以原内容新建个人规则（不覆盖内置 id）。
    fn copy_trigger_as_new(&mut self, ctx: &egui::Context, store: &OutputTriggerStore) {
        let Some(id) = self.selected_id.clone() else {
            return;
        };
        let Some(rule) = store.rules().into_iter().find(|rule| rule.id == id) else {
            return;
        };
        let pattern = rule.pattern.clone();
        self.load_rule(&rule);
        self.creating = true;
        self.selected_id = None;
        // 复制过来的是正则内容，默认落高级模式，避免误当关键词再转义一次。
        self.pattern = pattern;
        self.ot_simple_mode = false;
        self.set_status(crate::i18n::tr(
            ctx,
            "Loaded a copy. Saving creates a new personal rule.",
            "已载入副本。保存后会新建一条个人规则。",
        ));
    }

    fn set_error(&mut self, message: impl Into<String>) {
        self.error = message.into();
        self.status.clear();
    }

    fn set_status(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.error.clear();
    }

    /// #283：规则 ID 收进折叠详情，默认不显示。
    // --- 可点击链接（#186）：复制 #185 布局节奏，字段独立不串台 ---

    fn ensure_cmd_selection(&mut self, personal: &CmdAuditPersonalStore) {
        if self.cmd_creating {
            return;
        }
        self.cmd_personal_enabled = personal.personal_enabled();
        let rules = personal.rules();
        let selected_ok = self
            .cmd_selected_id
            .as_ref()
            .is_some_and(|id| rules.iter().any(|r| &r.id == id));
        if selected_ok {
            return;
        }
        if let Some(first) = rules.first() {
            self.load_cmd_rule(first);
        } else {
            self.clear_cmd_form();
        }
    }

    fn load_cmd_rule(&mut self, rule: &crate::core::cmd_audit::CmdAuditRule) {
        self.cmd_creating = false;
        self.cmd_selected_id = Some(rule.id.clone());
        self.cmd_name = rule.name.clone();
        self.cmd_pattern = rule.pattern.clone();
        self.cmd_match_type = rule.match_type.clone();
        self.cmd_action = rule.action.clone();
        self.cmd_description = rule.description.clone();
        self.cmd_priority = rule.priority;
        self.cmd_enabled = rule.enabled;
    }

    fn clear_cmd_form(&mut self) {
        self.cmd_creating = true;
        self.cmd_selected_id = None;
        self.cmd_name.clear();
        self.cmd_pattern.clear();
        self.cmd_match_type = "regex".to_string();
        self.cmd_action = "confirm".to_string();
        self.cmd_description.clear();
        self.cmd_priority = 100;
        self.cmd_enabled = true;
    }

    fn paint_command_checks(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        personal: &CmdAuditPersonalStore,
        engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
        module_enabled: bool,
        module_registry: Option<&std::sync::Arc<crate::capability::ModuleRegistry>>,
        app_settings: &mut crate::core::app_settings::AppSettings,
    ) {
        // #376 P1：模块关闭时只读——顶部说明 + 主 CTA，列表不可编辑；开启后走完整流程。
        if !module_enabled {
            rule_section_frame(theme, theme.surface_elevated()).show(ui, |ui| {
                let inner_w = crate::ui::layout_util::finite_content_width(ui);
                ui.set_min_width(inner_w);
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "Local command check is off. Rules below are read-only; enable the module to create or edit rules. Commands are not checked while it is off.",
                        "本地命令检查未开启。下方规则只读；启用模块后才能新建或编辑规则。未开启时命令不做检查。",
                    ))
                    .size(theme.font_size_body()),
                );
                ui.add_space(theme.spacing_xs());
                ui.horizontal(|ui| {
                    if crate::ui::chrome::panel_action_primary_button(
                        ui,
                        theme,
                        crate::i18n::tr(
                            ctx,
                            "Enable local command check",
                            "在本机启用命令检查",
                        ),
                    )
                    .clicked()
                    {
                        if let Some(reg) = module_registry {
                            reg.set_enabled(crate::modules::cmd_audit_local::MODULE_ID, true);
                            // #377 复审：与偏好页同款持久化链——registry + disabled_modules
                            // 双写并落盘，否则重启后按配置再次禁用。
                            app_settings
                                .disabled_modules
                                .retain(|id| id != crate::modules::cmd_audit_local::MODULE_ID);
                            let _ = app_settings.save();
                            reg.sync_effective_disabled(&app_settings.disabled_modules);
                            self.set_status(crate::i18n::tr(
                                ctx,
                                "Module enabled. You can now create and edit rules.",
                                "已启用模块，现在可以新建和编辑规则了。",
                            ));
                        }
                    }
                });
            });
            ui.add_space(theme.spacing_xs());
            self.paint_cmd_readonly_lists(ui, theme, ctx, personal, engine);
            if !self.error.is_empty() {
                ui.add_space(theme.spacing_sm());
                ui.label(
                    egui::RichText::new(&self.error)
                        .size(theme.font_size_caption())
                        .color(theme.color_danger_emphasis()),
                );
            }
            return;
        }

        ui.label(
            egui::RichText::new(crate::i18n::tr(
                ctx,
                "Local command check is on. Changes save immediately and take effect on the next command.",
                "本地命令检查已开启。修改保存即生效，下一条命令起按新规则检查。",
            ))
            .size(theme.font_size_caption())
            .color(theme.accent_color()),
        );
        ui.add_space(theme.spacing_xs());

        // #283：个人检查开关放到页签顶部，并配一句白话说明。
        let content_w = crate::ui::layout_util::finite_content_width(ui);
        ui.set_min_width(content_w);
        rule_section_frame(theme, theme.surface_elevated()).show(ui, |ui| {
            let inner_w = crate::ui::layout_util::finite_content_width(ui);
            ui.set_min_width(inner_w);
            let mut on = self.cmd_personal_enabled;
            if crate::ui::chrome::form_checkbox(
                ui,
                theme,
                &mut on,
                crate::i18n::tr(
                    ctx,
                    "Use my personal command checks on this machine",
                    "在本机启用我的个人命令检查",
                ),
            )
            .changed()
            {
                self.cmd_personal_enabled = on;
                personal.set_personal_enabled(on, engine);
                self.set_status(crate::i18n::tr(
                    ctx,
                    "Saved. Takes effect on the next command.",
                    "已保存，下一条命令即生效。",
                ));
            }
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    ctx,
                    "When this is on, your own rules run even without a team policy. When it is off, checks only run while a team policy is active.",
                    "打开后，即使没有团队策略，你写的个人规则也会在命令发出前检查；关闭时只有存在团队策略才会检查。",
                ))
                .size(theme.font_size_caption())
                .color(theme.text_tertiary()),
            );
        });

        // 方案 §7 三段式之一：个人规则（可 CRUD）——主交付。
        ui.add_space(theme.spacing_sm());
        rule_section_frame(theme, theme.surface_elevated()).show(ui, |ui| {
            let inner_w = crate::ui::layout_util::finite_content_width(ui);
            ui.set_min_width(inner_w);
            ui.heading(egui::RichText::new(crate::i18n::tr(
                ctx,
                "Personal rules",
                "个人规则",
            ))
            .size(theme.font_size_section_title()));
            ui.add_space(theme.spacing_xs());
            // #540：卡片已有 16px 内边，分栏行先扣左右与底边，避免列表/保存再叠成 32px。
            crate::ui::layout_util::show_split_row_bleed(
                ui,
                crate::ui::layout_util::split_pane_card_bleed_inset(),
                |ui| {
                    let row_w = crate::ui::layout_util::finite_content_width(ui);
                    let list_w = row_w * 0.34;
                    let cmd_h = ui.available_height().max(160.0);
                    let cols = crate::ui::chrome::SplitManagerColumns::begin_unfilled(
                        ui,
                        theme,
                        list_w,
                        cmd_h,
                    );
                    cols.show_left(ui, |ui| {
                        self.paint_cmd_list(
                            ui,
                            theme,
                            ctx,
                            personal,
                            engine,
                            ui.available_width(),
                        );
                    });
                    cols.show_right(ui, |ui| {
                        self.paint_cmd_editor(
                            ui,
                            theme,
                            ctx,
                            personal,
                            engine,
                            ui.available_width(),
                        );
                    });
                },
            );
        });
        if !self.error.is_empty() {
            ui.add_space(theme.spacing_sm());
            ui.label(
                egui::RichText::new(&self.error)
                    .size(theme.font_size_caption())
                    .color(theme.color_danger_emphasis()),
            );
        } else if !self.status.is_empty() {
            ui.add_space(theme.spacing_sm());
            ui.label(
                egui::RichText::new(&self.status)
                    .size(theme.font_size_caption())
                    .color(theme.text_secondary()),
            );
        }

        // 方案 §7 三段式之二：内置规则（只读 + 本地启停）。
        ui.add_space(theme.spacing_sm());
        rule_section_frame(theme, theme.surface_body()).show(ui, |ui| {
            let inner_w = crate::ui::layout_util::finite_content_width(ui);
            ui.set_min_width(inner_w);
            ui.heading(egui::RichText::new(crate::i18n::tr(
                ctx,
                "Built-in rules (read-only)",
                "内置规则（只读）",
            ))
            .size(theme.font_size_section_title()));
            self.paint_cmd_builtin(ui, theme, ctx, personal, engine);
        });

        // 方案 §7 三段式之三：团队规则（只读说明 + 生效条数）。
        // #283：没有团队策略时不占位，避免空标题。
        let team = engine
            .lock()
            .ok()
            .map(|e| (e.team_policy_active(), e.team_rule_count()));
        match team {
            Some((true, count)) => {
                ui.add_space(theme.spacing_sm());
                rule_section_frame(theme, theme.color_menu_popup_fill()).show(ui, |ui| {
                    let inner_w = crate::ui::layout_util::finite_content_width(ui);
                    ui.set_min_width(inner_w);
                    ui.heading(egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "Team rules (read-only)",
                        "团队规则（只读）",
                    ))
                    .size(theme.font_size_section_title()));
                    ui.label(
                        egui::RichText::new(format!(
                            "({count}) {}",
                            crate::i18n::tr(
                                ctx,
                                "Team policy is active. Team rules are managed on the server; the desktop cannot change them.",
                                "团队策略已激活。团队规则在服务端管理，桌面端不能修改。",
                            )
                        ))
                        .size(theme.font_size_caption())
                        .color(theme.text_tertiary()),
                    );
                });
            }
            Some((false, _)) => {}
            None => {
                ui.add_space(theme.spacing_sm());
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "Team rule status is unavailable.",
                        "团队规则状态不可用。",
                    ))
                    .size(theme.font_size_caption())
                    .color(theme.text_tertiary()),
                );
            }
        }
        ui.add_space(theme.spacing_sm());
        self.paint_cmd_footer(ui, theme, ctx, personal, engine);
    }

    /// #376 P1：模块关闭时的只读展示——个人规则与内置规则并列，无任何编辑控件。
    fn paint_cmd_readonly_lists(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        personal: &CmdAuditPersonalStore,
        engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
    ) {
        rule_section_frame(theme, theme.surface_elevated()).show(ui, |ui| {
            let inner_w = crate::ui::layout_util::finite_content_width(ui);
            ui.set_min_width(inner_w);
            ui.heading(egui::RichText::new(crate::i18n::tr(
                ctx,
                "Personal rules (read-only while the module is off)",
                "个人规则（模块关闭期间只读）",
            ))
            .size(theme.font_size_section_title()));
            ui.add_space(theme.spacing_xs());
            let mut rules = personal.rules();
            rules.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.id.cmp(&b.id)));
            if rules.is_empty() {
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "No personal rules yet.",
                        "还没有个人规则。",
                    ))
                    .size(theme.font_size_caption())
                    .color(theme.text_tertiary()),
                );
            }
            egui::ScrollArea::vertical()
                .id_salt("cmd_personal_rule_list_readonly")
                .max_height(220.0)
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    for rule in &rules {
                        let mut text = egui::RichText::new(cmd_rule_list_label(ctx, rule));
                        if !rule.enabled || rule.pattern.is_empty() {
                            text = text.color(theme.text_tertiary());
                        }
                        ui.label(text);
                    }
                });
        });
        ui.add_space(theme.spacing_sm());
        rule_section_frame(theme, theme.surface_body()).show(ui, |ui| {
            let inner_w = crate::ui::layout_util::finite_content_width(ui);
            ui.set_min_width(inner_w);
            ui.heading(egui::RichText::new(crate::i18n::tr(
                ctx,
                "Built-in rules (read-only)",
                "内置规则（只读）",
            ))
            .size(theme.font_size_section_title()));
            self.paint_cmd_builtin(ui, theme, ctx, personal, engine);
        });
    }

    fn paint_cmd_list(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        personal: &CmdAuditPersonalStore,
        engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
        width: f32,
    ) {
        ui.vertical(|ui| {
            ui.set_width(width.max(200.0));
            ui.horizontal(|ui| {
                if crate::ui::chrome::panel_header_new_button_with_label(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "New rule", "新建规则"),
                )
                .clicked()
                {
                    self.clear_cmd_form();
                    self.confirm_reset = false;
                }
                ui.label(
                    egui::RichText::new(rule_count_label(
                        ctx,
                        personal.rules().len(),
                        MAX_PERSONAL_RULES,
                    ))
                    .size(theme.font_size_caption())
                    .color(theme.text_tertiary()),
                );
            });
            ui.add_space(theme.spacing_xs());
            let mut rules = personal.rules();
            rules.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.id.cmp(&b.id)));
            let mut toggles: Vec<(String, bool)> = Vec::new();
            let mut pick: Option<String> = None;
            egui::ScrollArea::vertical()
                .id_salt("cmd_personal_rule_list")
                .max_height(300.0)
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    if rules.is_empty() {
                        // #283：只保留列表上方的「新建规则」入口，去掉重复按钮。
                        ui.label(
                            egui::RichText::new(crate::i18n::tr(
                                ctx,
                                "No personal rules yet. Use New rule above to add one.",
                                "还没有个人规则。用上方的「新建规则」添加一条。",
                            ))
                            .size(theme.font_size_caption())
                            .color(theme.text_tertiary()),
                        );
                        return;
                    }
                    for rule in &rules {
                        ui.horizontal(|ui| {
                            let mut on = rule.enabled;
                            if crate::ui::chrome::form_checkbox_with_id(
                                ui,
                                theme,
                                ("cmd_rule_list_enabled", rule.id.as_str()),
                                &mut on,
                                "",
                            )
                            .changed()
                            {
                                toggles.push((rule.id.clone(), on));
                            }
                            let selected = self.cmd_selected_id.as_deref()
                                == Some(rule.id.as_str())
                                && !self.cmd_creating;
                            let mut text =
                                egui::RichText::new(cmd_rule_list_label(ctx, rule));
                            if !rule.enabled || rule.pattern.is_empty() {
                                text = text.color(theme.text_tertiary());
                            }
                            if ui.selectable_label(selected, text).clicked() {
                                pick = Some(rule.id.clone());
                            }
                        });
                    }
                });
            for (id, enabled) in toggles {
                self.confirm_reset = false;
                if let Some(mut rule) = personal.rules().into_iter().find(|r| r.id == id) {
                    rule.enabled = enabled;
                    let draft = PersonalDraft {
                        id: Some(rule.id.clone()),
                        name: rule.name.clone(),
                        pattern: rule.pattern.clone(),
                        match_type: rule.match_type.clone(),
                        action: rule.action.clone(),
                        scope: rule.scope.clone(),
                        description: rule.description.clone(),
                        priority: rule.priority,
                        enabled: rule.enabled,
                    };
                    if let Err(err) = personal.upsert(draft, engine) {
                        self.set_error(err.explain(crate::i18n::language(ctx)
                            == crate::i18n::UiLanguage::Zh));
                    } else if let Some(err) = personal.last_save_error() {
                        self.set_error(save_failed(ctx, &err));
                    }
                }
            }
            if let Some(id) = pick {
                if let Some(rule) = personal.rules().into_iter().find(|r| r.id == id) {
                    self.load_cmd_rule(&rule);
                    self.confirm_reset = false;
                }
            }
        });
    }

    fn paint_cmd_editor(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        personal: &CmdAuditPersonalStore,
        engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
        width: f32,
    ) {
        // #551：空表单或长表单时「保存」超出默认窗口底缘；编辑区滚动即可达，
        // 不改变 #539 的行对齐和 #540 的卡片内边。
        ui.vertical(|ui| {
            let width = width.max(280.0);
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .id_salt("cmd_rule_editor")
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    ui.set_width(width);
                    self.paint_cmd_editor_inner(ui, theme, ctx, personal, engine, width);
                });
        });
    }

    fn paint_cmd_editor_inner(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        personal: &CmdAuditPersonalStore,
        engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
        width: f32,
    ) {
        ui.vertical(|ui| {
            let width = width.max(280.0);
            ui.set_width(width);
            // #283：规则 ID 收进详情，默认不占版面。
            // #540：栏内已有 16px 上内边，这里不再额外加 2px。
            crate::ui::chrome::form_field_label(
                ui,
                theme,
                crate::i18n::tr(ctx, "Rule name", "规则名称"),
            );
            crate::ui::chrome::form_singleline_field_boxed_with_align(
                ui,
                theme,
                egui::Id::unique("cmd_rule_name"),
                &mut self.cmd_name,
                crate::i18n::tr(ctx, "e.g. Protect production DB", "例如：保护生产库"),
                width,
                false,
                egui::Align2::LEFT_CENTER,
            );
            ui.add_space(theme.spacing_sm());
            crate::ui::chrome::form_field_label(
                ui,
                theme,
                crate::i18n::tr(ctx, "Match pattern", "匹配模式"),
            );
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    ctx,
                    "What to match (regex allowed)",
                    "要匹配的内容长什么样（可用正则）",
                ))
                .size(theme.font_size_caption())
                .color(theme.text_tertiary()),
            );
            crate::ui::chrome::form_multiline_field_with_hint(
                ui,
                theme,
                egui::Id::unique("cmd_rule_pattern"),
                &mut self.cmd_pattern,
                "rm\\s+-rf\\s+/",
                width,
                3,
                false,
            );
            if let Some(message) = live_cmd_pattern_error(ctx, &self.cmd_pattern, &self.cmd_match_type) {
                ui.label(
                    egui::RichText::new(message)
                        .size(theme.font_size_caption())
                        .color(theme.color_danger_emphasis()),
                );
            }
            ui.add_space(theme.spacing_sm());
            let combo_w = (width * 0.3).clamp(110.0, 190.0);
            // #539：标签同一行、说明在动作标签和下拉之间、两个下拉与「启用」同一行居中。
            if paint_cmd_match_action_row(
                ui,
                theme,
                ctx,
                &mut self.cmd_match_type,
                &mut self.cmd_action,
                &mut self.cmd_enabled,
                combo_w,
            )
            .enabled_changed
            {
                self.confirm_reset = false;
            }
            ui.add_space(theme.spacing_sm());
            crate::ui::chrome::form_control_row(ui, theme, |ui| {
                crate::ui::chrome::form_inline_label(
                    ui,
                    theme,
                    crate::i18n::tr(
                        ctx,
                        "Priority (lower matches first)",
                        "优先级（越小越先匹配）",
                    ),
                );
                let mut prio = self.cmd_priority.max(0).min(255) as u32;
                crate::ui::chrome::form_u32_stepper(
                    ui,
                    theme,
                    egui::Id::unique("cmd_rule_priority"),
                    &mut prio,
                    0..=255,
                    1,
                );
                self.cmd_priority = prio as i32;
            });
            ui.add_space(theme.spacing_sm());
            ui.horizontal(|ui| {
                if crate::ui::chrome::panel_action_primary_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Save", "保存"),
                )
                .clicked()
                {
                    self.save_cmd_editor(ctx, personal, engine);
                }
                if self.cmd_selected_id.is_some() && !self.cmd_creating {
                    if crate::ui::chrome::panel_action_button(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Delete", "删除"),
                    )
                    .clicked()
                    {
                        self.delete_cmd_selected(ctx, personal, engine);
                    }
                }
            });
        });
    }

    fn paint_cmd_builtin(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        personal: &CmdAuditPersonalStore,
        engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
    ) {
        let disabled_ids = personal.disabled_builtin_ids();
        let builtin = match engine.lock() {
            Ok(e) => e.builtin_overview(),
            Err(_) => return,
        };
        ui.label(
            egui::RichText::new(crate::i18n::tr(
                ctx,
                "Bundled with the app. You can disable individual rules on this machine; the patterns themselves cannot be edited here.",
                "随应用内置。可以在本机停用某条规则; 规则正文不能在这里修改。",
            ))
            .size(theme.font_size_caption())
            .color(theme.text_tertiary()),
        );
        ui.add_space(theme.spacing_xs());
        egui::ScrollArea::vertical()
            .id_salt("cmd_builtin_list")
            .max_height(220.0)
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                for b in &builtin {
                    let disabled = disabled_ids.iter().any(|id| id == &b.id);
                    let (title, hint) =
                        crate::i18n::builtin_rules::builtin_copy(ctx, &b.id, &b.message);
                    ui.horizontal(|ui| {
                        // #187 复审：勾选=启用（悬停文案同口径），避免极性反直觉。
                        let mut on = !disabled;
                        if crate::ui::chrome::form_checkbox_with_id(
                            ui,
                            theme,
                            ("cmd_builtin_enabled", b.id.as_str()),
                            &mut on,
                            "",
                        )
                        .on_hover_text(crate::i18n::tr(
                            ctx,
                            "Uncheck to disable this built-in rule locally",
                            "取消勾选可在本机停用这条内置规则",
                        ))
                        .changed()
                        {
                            personal.set_builtin_disabled(&b.id, !on, engine);
                            self.set_status(crate::i18n::tr(
                                ctx,
                                "Saved. Takes effect on the next command.",
                                "已保存，下一条命令即生效。",
                            ));
                        }
                        ui.vertical(|ui| {
                            let mut title_rt = egui::RichText::new(title);
                            if disabled {
                                title_rt = title_rt.color(theme.text_tertiary());
                            }
                            // #283：悬停即可预览匹配模式，不必展开。
                            ui.label(title_rt).on_hover_text(
                                egui::RichText::new(&b.pattern).monospace().size(
                                    theme.font_size_caption(),
                                ),
                            );
                            if !hint.is_empty() {
                                ui.label(
                                    egui::RichText::new(hint)
                                        .size(theme.font_size_caption())
                                        .color(theme.text_tertiary()),
                                );
                            }
                            egui::CollapsingHeader::new(crate::i18n::tr(
                                ctx,
                                "Pattern",
                                "正则",
                            ))
                            .id_salt(("cmd_builtin_pat", b.id.as_str()))
                            .default_open(true)
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&b.pattern)
                                        .size(theme.font_size_caption())
                                        .color(theme.text_tertiary())
                                        .monospace(),
                                );
                            });
                        });
                    });
                }
            });
    }

    fn paint_cmd_footer(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        personal: &CmdAuditPersonalStore,
        engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
    ) {
        // #283：个人检查开关已移到页签顶部，这里只留清空与导入导出。
        let reset_label = if self.confirm_reset {
            crate::i18n::tr(
                ctx,
                "Click again to clear personal rules and re-enable all built-in rules",
                "再点一次，确认清空个人规则并恢复全部内置规则",
            )
        } else {
            crate::i18n::tr(
                ctx,
                "Reset to built-in",
                "恢复内置",
            )
        };
        if crate::ui::chrome::panel_action_button(ui, theme, reset_label).clicked() {
            if self.confirm_reset {
                match personal.reset_to_builtin(engine) {
                    Ok(()) => {
                        self.cmd_creating = false;
                        self.cmd_selected_id = None;
                        self.cmd_personal_enabled = false;
                        self.ensure_cmd_selection(personal);
                        self.confirm_reset = false;
                        self.set_status(crate::i18n::tr(
                            ctx,
                            "Personal rules cleared. Takes effect on the next command.",
                            "已清空个人规则，下一条命令即生效。",
                        ));
                    }
                    Err(err) => self.set_error(save_failed(ctx, &err)),
                }
            } else {
                self.confirm_reset = true;
                self.status.clear();
                self.error.clear();
            }
        }
        egui::CollapsingHeader::new(crate::i18n::tr(
            ctx,
            "Import / export rules (JSON)",
            "导入 / 导出规则文件（JSON）",
        ))
        .id_salt("cmd_personal_import_export")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    ctx,
                    "Import replaces every current personal rule. A broken file leaves the current rules untouched.",
                    "导入会替换当前全部个人规则。文件损坏时不会改掉现有规则。",
                ))
                .size(theme.font_size_caption())
                .color(theme.text_tertiary()),
            );
            ui.add_space(theme.spacing_xs());
            ui.horizontal(|ui| {
                if crate::ui::chrome::panel_action_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Export JSON…", "导出 JSON…"),
                )
                .clicked()
                {
                    self.export_cmd_json(ctx, personal);
                }
                if crate::ui::chrome::panel_action_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Import JSON…", "导入 JSON…"),
                )
                .clicked()
                {
                    self.import_cmd_json(ctx, personal, engine);
                }
            });
        });
    }

    fn save_cmd_editor(
        &mut self,
        ctx: &egui::Context,
        personal: &CmdAuditPersonalStore,
        engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
    ) {
        self.confirm_reset = false;
        let draft = PersonalDraft {
            id: if self.cmd_creating {
                None
            } else {
                self.cmd_selected_id.clone()
            },
            name: self.cmd_name.clone(),
            pattern: self.cmd_pattern.clone(),
            match_type: self.cmd_match_type.clone(),
            action: self.cmd_action.clone(),
            scope: "command".to_string(),
            description: self.cmd_description.clone(),
            priority: self.cmd_priority,
            enabled: self.cmd_enabled,
        };
        match personal.upsert(draft, engine) {
            Ok(rule) => {
                if let Some(err) = personal.last_save_error() {
                    self.load_cmd_rule(&rule);
                    self.set_error(save_failed(ctx, &err));
                    return;
                }
                self.load_cmd_rule(&rule);
                self.set_status(crate::i18n::tr(
                    ctx,
                    "Saved. Takes effect on the next command.",
                    "已保存，下一条命令即生效。",
                ));
            }
            Err(err) => self.set_error(err.explain(
                crate::i18n::language(ctx) == crate::i18n::UiLanguage::Zh,
            )),
        }
    }

    fn delete_cmd_selected(
        &mut self,
        ctx: &egui::Context,
        personal: &CmdAuditPersonalStore,
        engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
    ) {
        self.confirm_reset = false;
        let Some(id) = self.cmd_selected_id.clone() else {
            return;
        };
        if !personal.delete(&id, engine) {
            self.set_error(PersonalRuleError::NotFound.explain(
                crate::i18n::language(ctx) == crate::i18n::UiLanguage::Zh,
            ));
            return;
        }
        if let Some(err) = personal.last_save_error() {
            self.set_error(save_failed(ctx, &err));
        } else {
            self.set_status(crate::i18n::tr(
                ctx,
                "Deleted. Takes effect on the next command.",
                "已删除，下一条命令即生效。",
            ));
        }
        self.cmd_creating = false;
        self.cmd_selected_id = None;
        self.ensure_cmd_selection(personal);
    }

    fn export_cmd_json(&mut self, ctx: &egui::Context, personal: &CmdAuditPersonalStore) {
        self.confirm_reset = false;
        let Some(dest) = crate::ui::file_dialog::FileDialog::new()
            .set_title(crate::i18n::tr(
                ctx,
                "Export personal command check rules",
                "导出个人命令检查规则",
            ))
            .add_filter("JSON", &["json"])
            .set_file_name("mistterm-cmd-audit-personal-rules.json")
            .save_file()
        else {
            return;
        };
        match std::fs::write(&dest, personal.export_json()) {
            Ok(()) => self.set_status(match crate::i18n::language(ctx) {
                crate::i18n::UiLanguage::Zh => format!("已导出 {}", dest.display()),
                crate::i18n::UiLanguage::En => format!("Exported {}", dest.display()),
            }),
            Err(err) => self.set_error(format!(
                "{}{err}",
                crate::i18n::tr(ctx, "Export failed: ", "导出失败: ")
            )),
        }
    }

    fn import_cmd_json(
        &mut self,
        ctx: &egui::Context,
        personal: &CmdAuditPersonalStore,
        engine: &std::sync::Arc<std::sync::Mutex<crate::core::cmd_audit::CmdAuditEngine>>,
    ) {
        self.confirm_reset = false;
        let Some(src) = crate::ui::file_dialog::FileDialog::new()
            .set_title(crate::i18n::tr(
                ctx,
                "Import personal command check rules",
                "导入个人命令检查规则",
            ))
            .add_filter("JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        let text = match std::fs::read_to_string(&src) {
            Ok(text) => text,
            Err(err) => {
                self.set_error(format!(
                    "{}{err}",
                    crate::i18n::tr(ctx, "Could not read file: ", "无法读取文件: ")
                ));
                return;
            }
        };
        match personal.import_json(&text, engine) {
            Ok(count) => {
                self.cmd_personal_enabled = personal.personal_enabled();
                self.cmd_creating = false;
                self.cmd_selected_id = None;
                self.ensure_cmd_selection(personal);
                self.set_status(match crate::i18n::language(ctx) {
                    crate::i18n::UiLanguage::Zh => {
                        format!("已导入 {count} 条，下一条命令即生效。")
                    }
                    crate::i18n::UiLanguage::En => format!(
                        "Imported {count} rules. Takes effect on the next command."
                    ),
                });
            }
            Err(err) => self.set_error(err.explain(
                crate::i18n::language(ctx) == crate::i18n::UiLanguage::Zh,
            )),
        }
    }

    fn ensure_link_selection(&mut self, store: &DisplayLinkStore) {
        if self.link_creating {
            return;
        }
        let rules = store.rules();
        let selected_ok = self
            .link_selected_id
            .as_ref()
            .is_some_and(|id| rules.iter().any(|rule| &rule.id == id));
        if selected_ok {
            return;
        }
        if let Some(first) = rules.first() {
            self.load_link_rule(first);
        } else {
            self.clear_link_form();
        }
    }

    fn load_link_rule(&mut self, rule: &DisplayLinkRule) {
        self.link_creating = false;
        self.link_selected_id = Some(rule.id.clone());
        self.link_pattern = rule.pattern.clone();
        // #283：纯字面量并列的正则回填到简单模式，其余留在高级模式。
        match pattern_to_keywords(&rule.pattern) {
            Some(keywords) => {
                self.link_simple_mode = true;
                self.link_keywords = keywords;
            }
            None => {
                self.link_simple_mode = false;
                self.link_keywords.clear();
            }
        }
        self.link_category = if rule.category.is_empty() {
            "path".to_string()
        } else {
            rule.category.clone()
        };
        self.link_action = rule.action.clone();
        self.link_priority = u32::from(rule.priority);
        self.link_enabled = rule.enabled;
    }

    fn clear_link_form(&mut self) {
        self.link_creating = true;
        self.link_selected_id = None;
        self.link_pattern.clear();
        self.link_simple_mode = true;
        self.link_keywords.clear();
        self.link_category = "path".to_string();
        self.link_action = "sftp-open".to_string();
        self.link_priority = 100;
        self.link_enabled = true;
    }

    /// #283：内置链接规则 → 以原内容新建个人规则。
    fn copy_link_as_new(&mut self, ctx: &egui::Context, store: &DisplayLinkStore) {
        let Some(id) = self.link_selected_id.clone() else {
            return;
        };
        let Some(rule) = store.rules().into_iter().find(|rule| rule.id == id) else {
            return;
        };
        let pattern = rule.pattern.clone();
        self.load_link_rule(&rule);
        self.link_creating = true;
        self.link_selected_id = None;
        // 复制过来的是正则内容，默认落高级模式。
        self.link_pattern = pattern;
        self.link_simple_mode = false;
        self.set_status(crate::i18n::tr(
            ctx,
            "Loaded a copy. Saving creates a new personal rule.",
            "已载入副本。保存后会新建一条个人规则。",
        ));
    }

    fn paint_display_link(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        store: &DisplayLinkStore,
        module_enabled: bool,
    ) {
        if !module_enabled {
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    ctx,
                    "This module is off (Preferences or an advanced override). You can still edit rules; they apply only after you turn the module on.",
                    "此模块当前已关闭（偏好或高级覆盖）。规则仍可编辑；打开模块后才会生效。",
                ))
                .size(theme.font_size_caption())
                .color(theme.accent_color()),
            );
            ui.add_space(theme.spacing_xs());
        }
        let source = if store.customized() {
            crate::i18n::tr(
                ctx,
                "Using your saved rules. Changes apply to the next redrawn screen. No restart.",
                "正在使用已保存的规则。改完后终端重绘即生效，不用重启。",
            )
        } else {
            crate::i18n::tr(
                ctx,
                "Built-in rules are in effect until you edit them. Changes apply to the next redrawn screen. No restart.",
                "尚未自定义，正在使用内置规则。改完后终端重绘即生效，不用重启。",
            )
        };
        ui.label(
            egui::RichText::new(source)
                .size(theme.font_size_caption())
                .color(theme.text_tertiary()),
        );
        ui.add_space(theme.spacing_sm());
        // #555：说明文字和下方分栏之间同样留 16px 空隙，不再贴死。
        let body_h = (ui.available_height() - 72.0).max(200.0);
        crate::ui::chrome::show_split_manager_row_gap_below_toolbar(ui, theme, |ui| {
            let content_w = ui.available_width();
            ui.set_min_width(content_w);
            // #551：左列表加宽，长标题（如「打开错误路径说明」）不再贴中缝被裁掉。
            let list_w = content_w * 0.44;
            let cols = crate::ui::chrome::SplitManagerColumns::begin(ui, theme, list_w, body_h);
            cols.show_left(ui, |ui| self.paint_link_list(ui, theme, ctx, store, ui.available_width()));
            cols.show_right(ui, |ui| self.paint_link_editor(ui, theme, ctx, store, ui.available_width()));
        });
        if !self.error.is_empty() {
            ui.add_space(theme.spacing_sm());
            ui.label(
                egui::RichText::new(&self.error)
                    .size(theme.font_size_caption())
                    .color(theme.color_danger_emphasis()),
            );
        } else if !self.status.is_empty() {
            ui.add_space(theme.spacing_sm());
            ui.label(
                egui::RichText::new(&self.status)
                    .size(theme.font_size_caption())
                    .color(theme.text_secondary()),
            );
        }
        ui.add_space(theme.spacing_sm());
        self.paint_link_footer(ui, theme, ctx, store);
    }

    fn paint_link_list(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        store: &DisplayLinkStore,
        width: f32,
    ) {
        ui.vertical(|ui| {
            ui.set_width(width.max(200.0));
            ui.horizontal(|ui| {
                if crate::ui::chrome::panel_header_new_button_with_label(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "New rule", "新建规则"),
                )
                .clicked()
                {
                    self.clear_link_form();
                    self.confirm_reset = false;
                }
                ui.label(
                    egui::RichText::new(rule_count_label(ctx, store.rules().len(), MAX_RULES))
                        .size(theme.font_size_caption())
                        .color(theme.text_tertiary()),
                );
            });
            ui.add_space(theme.spacing_xs());
            let mut rules = store.rules();
            rules.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.id.cmp(&b.id)));
            let mut toggles: Vec<(String, bool)> = Vec::new();
            let mut pick: Option<String> = None;
            egui::ScrollArea::vertical()
                .id_salt("display_link_rule_list")
                .max_height(340.0)
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    if rules.is_empty() {
                        ui.label(
                            egui::RichText::new(crate::i18n::tr(
                                ctx,
                                "No personal rules yet. Create one to confirm, block, or notify when something matches.",
                                "还没有个人规则。新建一条，在匹配到危险命令或目标输出时按你的动作处理。",
                            ))
                            .size(theme.font_size_caption())
                            .color(theme.text_tertiary()),
                        );
                        ui.add_space(theme.spacing_xs());
                        if crate::ui::chrome::panel_action_primary_button(
                            ui,
                            theme,
                            crate::i18n::tr(ctx, "+ New rule", "+ 新建规则"),
                        )
                        .clicked()
                        {
                            self.clear_link_form();
                            self.confirm_reset = false;
                        }
                        return;
                    }
                    for rule in &rules {
                        ui.horizontal(|ui| {
                            let mut on = rule.enabled;
                            if crate::ui::chrome::form_checkbox_with_id(
                                ui,
                                theme,
                                ("link_rule_list_enabled", rule.id.as_str()),
                                &mut on,
                                "",
                            )
                            .on_hover_text(crate::i18n::tr(
                                ctx,
                                "Enable or disable this rule",
                                "启用或停用这条规则",
                            ))
                            .changed()
                            {
                                toggles.push((rule.id.clone(), on));
                            }
                            let selected = self.link_selected_id.as_deref()
                                == Some(rule.id.as_str())
                                && !self.link_creating;
                            let mut text =
                                egui::RichText::new(link_rule_list_label(ctx, rule));
                            if !rule.enabled || rule.pattern_error.is_some() {
                                text = text.color(theme.text_tertiary());
                            }
                            // #551：horizontal_wrapped 让标题换行而不是在中缝被裁。
                            ui.horizontal_wrapped(|ui| {
                                if ui.selectable_label(selected, text).clicked() {
                                    pick = Some(rule.id.clone());
                                }
                            });
                        });
                        if rule.pattern_error.is_some() {
                            ui.label(
                                egui::RichText::new(crate::i18n::tr(
                                    ctx,
                                    "Invalid regular expression. This rule will not match.",
                                    "正则无效，这条规则不会命中。",
                                ))
                                .size(theme.font_size_caption())
                                .color(theme.color_danger_emphasis()),
                            );
                        }
                    }
                });
            for (id, enabled) in toggles {
                self.confirm_reset = false;
                if let Err(err) = store.set_enabled(&id, enabled) {
                    self.set_error(explain_link_rule_error(ctx, &err));
                } else if let Some(err) = store.last_save_error() {
                    self.set_error(save_failed(ctx, &err));
                } else {
                    self.set_status(crate::i18n::tr(
                        ctx,
                        "Saved. Takes effect on the next redrawn screen.",
                        "已保存，终端重绘即生效。",
                    ));
                    if self.link_selected_id.as_deref() == Some(id.as_str()) {
                        self.link_enabled = enabled;
                    }
                }
            }
            if let Some(id) = pick {
                if let Some(rule) = store.rules().into_iter().find(|rule| rule.id == id) {
                    self.load_link_rule(&rule);
                    self.confirm_reset = false;
                }
            }
        });
    }

    fn paint_link_editor(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        store: &DisplayLinkStore,
        width: f32,
    ) {
        // #551：与输出触发编辑区同口径——内容超高时滚动，「保存 / 删除」完整可见。
        ui.vertical(|ui| {
            let width = width.max(280.0);
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .id_salt("display_link_rule_editor")
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    ui.set_width(width);
                    self.paint_link_editor_inner(ui, theme, ctx, store, width);
                });
        });
    }

    fn paint_link_editor_inner(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        store: &DisplayLinkStore,
        width: f32,
    ) {
        ui.vertical(|ui| {
            let width = width.max(280.0);
            ui.set_width(width);
            // #283：规则 ID 收进详情，默认不占版面。
            // #540：栏内已有 16px 上内边，这里不再额外加 2px。
            let mut enabled = self.link_enabled;
            if crate::ui::chrome::form_checkbox(
                ui,
                theme,
                &mut enabled,
                crate::i18n::tr(ctx, "Enabled", "启用"),
            )
            .changed()
            {
                self.link_enabled = enabled;
                self.confirm_reset = false;
            }
            ui.add_space(theme.spacing_sm());
            paint_simple_mode_switch(
                ui,
                theme,
                ctx,
                "link_simple_mode",
                &mut self.link_simple_mode,
                &mut self.link_keywords,
                &mut self.link_pattern,
            );
            ui.add_space(theme.spacing_xs());
            if self.link_simple_mode {
                crate::ui::chrome::form_field_label(
                    ui,
                    theme,
                    crate::i18n::tr(
                        ctx,
                        "Keywords (comma or newline separated)",
                        "关键词（逗号或换行分隔）",
                    ),
                );
                crate::ui::chrome::form_multiline_field_with_hint(
                    ui,
                    theme,
                    egui::Id::unique("display_link_keywords"),
                    &mut self.link_keywords,
                    crate::i18n::tr(ctx, "/var/log, 10.0.0, https://", "/var/log, 10.0.0, https://"),
                    width,
                    4,
                    false,
                );
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "Any keyword appearing in the output becomes a link. No regular expression needed.",
                        "输出里出现任意一个关键词就会变成链接，不需要写正则。",
                    ))
                    .size(theme.font_size_caption())
                    .color(theme.text_tertiary()),
                );
            } else {
                crate::ui::chrome::form_field_label(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Pattern (regular expression)", "匹配模式（正则）"),
                );
                crate::ui::chrome::form_multiline_field_with_hint(
                    ui,
                    theme,
                    egui::Id::unique("display_link_pattern"),
                    &mut self.link_pattern,
                    "https?://\\S+",
                    width,
                    4,
                    false,
                );
                if let Some(message) = live_link_pattern_error(ctx, &self.link_pattern) {
                    ui.label(
                        egui::RichText::new(message)
                            .size(theme.font_size_caption())
                            .color(theme.color_danger_emphasis()),
                    );
                }
            }
            ui.add_space(theme.spacing_sm());
            let combo_w = (width * 0.48).clamp(140.0, 240.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    crate::ui::chrome::form_field_label(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Category", "类别"),
                    );
                    let selected = link_category_label(ctx, &self.link_category);
                    crate::ui::chrome::form_combo(
                        ui,
                        theme,
                        "display_link_category",
                        selected,
                        combo_w,
                        |ui| {
                            for category in ["url", "errno", "ip", "path"] {
                                ui.selectable_value(
                                    &mut self.link_category,
                                    category.to_string(),
                                    link_category_label(ctx, category),
                                );
                            }
                        },
                    );
                });
                ui.vertical(|ui| {
                    crate::ui::chrome::form_field_label(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Click action", "点击动作"),
                    );
                    let selected = link_action_label(ctx, &self.link_action);
                    crate::ui::chrome::form_combo(
                        ui,
                        theme,
                        "display_link_action",
                        selected,
                        combo_w,
                        |ui| {
                            for action in ACTION_WHITELIST {
                                ui.selectable_value(
                                    &mut self.link_action,
                                    action.to_string(),
                                    link_action_label(ctx, action),
                                );
                            }
                        },
                    );
                });
            });
            ui.add_space(theme.spacing_sm());
            crate::ui::chrome::form_control_row(ui, theme, |ui| {
                crate::ui::chrome::form_inline_label(
                    ui,
                    theme,
                    crate::i18n::tr(
                        ctx,
                        "Priority (lower matches first)",
                        "优先级（越小越先匹配）",
                    ),
                );
                crate::ui::chrome::form_u32_stepper(
                    ui,
                    theme,
                    egui::Id::unique("display_link_priority"),
                    &mut self.link_priority,
                    0..=255,
                    1,
                );
            });
            ui.add_space(theme.spacing_sm());
            ui.horizontal(|ui| {
                if crate::ui::chrome::panel_action_primary_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Save", "保存"),
                )
                .clicked()
                {
                    self.save_link_editor(ctx, store);
                }
                if self.link_selected_id.is_some() && !self.link_creating {
                    if crate::ui::chrome::panel_action_button(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Delete", "删除"),
                    )
                    .clicked()
                    {
                        self.delete_link_selected(ctx, store);
                    }
                }
            });
            // #283：内置规则可复制内容新建个人规则。
            if !self.link_creating
                && self
                    .link_selected_id
                    .as_deref()
                    .is_some_and(|id| is_builtin_link_rule(id))
            {
                if crate::ui::chrome::panel_action_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Copy and edit as a new personal rule", "复制并编辑为个人规则"),
                )
                .on_hover_text(crate::i18n::tr(
                    ctx,
                    "Built-in rules are read-only conceptually. This loads a copy; saving creates a new personal rule.",
                    "内置规则不建议直接改。这里载入一份副本，保存后会新建一条个人规则。",
                ))
                .clicked()
                {
                    self.copy_link_as_new(ctx, store);
                }
            }
        });
    }

    fn paint_link_footer(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        store: &DisplayLinkStore,
    ) {
        let reset_label = if self.confirm_reset {
            crate::i18n::tr(
                ctx,
                "Click again to restore built-in rules",
                "再点一次，确认恢复内置规则",
            )
        } else {
            crate::i18n::tr(ctx, "Restore built-in rules", "恢复内置规则")
        };
        if crate::ui::chrome::panel_action_button(ui, theme, reset_label).clicked() {
            if self.confirm_reset {
                match store.reset_to_builtin() {
                    Ok(()) => {
                        self.link_creating = false;
                        self.link_selected_id = None;
                        self.ensure_link_selection(store);
                        self.confirm_reset = false;
                        self.set_status(crate::i18n::tr(
                            ctx,
                            "Built-in rules restored. Takes effect on the next redrawn screen.",
                            "已恢复内置规则，终端重绘即生效。",
                        ));
                    }
                    Err(err) => self.set_error(save_failed(ctx, &err)),
                }
            } else {
                self.confirm_reset = true;
                self.status.clear();
                self.error.clear();
            }
        }
        ui.add_space(theme.spacing_sm());
        egui::CollapsingHeader::new(crate::i18n::tr(
            ctx,
            "How a link shows up",
            "怎样看到链接",
        ))
        .id_salt("display_link_help")
        .default_open(true)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    ctx,
                    "Built-in rules already highlight paths, error codes, IPs, and URLs in terminal output. Hover or right-click a hit to use the click action. Path hits inside system binary directories (/usr/bin etc.) are never linked. A line shows at most 16 links.",
                    "内置规则已经在终端输出里识别路径/错误码/IP/URL. 悬停或右键命中片段即可使用对应动作。系统二进制目录 (/usr/bin 等) 下的路径不画链接。单行最多 16 个链接。",
                ))
                .size(theme.font_size_caption())
                .color(theme.text_tertiary()),
            );
        });
        egui::CollapsingHeader::new(crate::i18n::tr(
            ctx,
            "Import / export rules (JSON)",
            "导入 / 导出规则文件（JSON）",
        ))
        .id_salt("display_link_import_export")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    ctx,
                    "Import replaces every current rule. Invalid patterns are kept but do not match. A broken file leaves the current rules untouched.",
                    "导入会替换当前全部规则。无效正则会留下但不会命中。文件损坏时不会改掉现有规则。",
                ))
                .size(theme.font_size_caption())
                .color(theme.text_tertiary()),
            );
            ui.add_space(theme.spacing_xs());
            ui.horizontal(|ui| {
                if crate::ui::chrome::panel_action_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Export JSON…", "导出 JSON…"),
                )
                .clicked()
                {
                    self.export_link_json(ctx, store);
                }
                if crate::ui::chrome::panel_action_button(
                    ui,
                    theme,
                    crate::i18n::tr(ctx, "Import JSON…", "导入 JSON…"),
                )
                .clicked()
                {
                    self.import_link_json(ctx, store);
                }
            });
        });
    }

    fn save_link_editor(&mut self, ctx: &egui::Context, store: &DisplayLinkStore) {
        self.confirm_reset = false;
        // #283：简单模式把关键词列表转成「任一关键词出现即命中」的正则。
        let pattern = if self.link_simple_mode {
            let converted = keywords_to_pattern(&self.link_keywords);
            if converted.is_empty() {
                self.set_error(crate::i18n::tr(
                    ctx,
                    "Add at least one keyword. Nothing was saved.",
                    "请至少填写一个关键词。没有保存。",
                ));
                return;
            }
            converted
        } else {
            self.link_pattern.clone()
        };
        if let Err(err) = check_link_pattern(&pattern) {
            self.set_error(explain_link_rule_error(ctx, &err));
            return;
        }
        let draft = LinkRuleDraft {
            id: if self.link_creating {
                None
            } else {
                self.link_selected_id.clone()
            },
            pattern,
            category: self.link_category.clone(),
            action: self.link_action.clone(),
            enabled: self.link_enabled,
            priority: self.link_priority.min(255) as u8,
        };
        match store.upsert(draft) {
            Ok(rule) => {
                if let Some(err) = store.last_save_error() {
                    self.load_link_rule(&rule);
                    self.set_error(save_failed(ctx, &err));
                    return;
                }
                self.load_link_rule(&rule);
                self.set_status(crate::i18n::tr(
                    ctx,
                    "Saved. Takes effect on the next redrawn screen.",
                    "已保存，终端重绘即生效。",
                ));
            }
            Err(err) => self.set_error(explain_link_rule_error(ctx, &err)),
        }
    }

    fn delete_link_selected(&mut self, ctx: &egui::Context, store: &DisplayLinkStore) {
        self.confirm_reset = false;
        let Some(id) = self.link_selected_id.clone() else {
            return;
        };
        if !store.delete(&id) {
            self.set_error(explain_link_rule_error(ctx, &LinkRuleError::NotFound));
            return;
        }
        if let Some(err) = store.last_save_error() {
            self.set_error(save_failed(ctx, &err));
        } else {
            self.set_status(crate::i18n::tr(
                ctx,
                "Deleted. Takes effect on the next redrawn screen.",
                "已删除，终端重绘即生效。",
            ));
        }
        self.link_creating = false;
        self.link_selected_id = None;
        self.ensure_link_selection(store);
    }

    fn export_link_json(&mut self, ctx: &egui::Context, store: &DisplayLinkStore) {
        self.confirm_reset = false;
        let Some(dest) = crate::ui::file_dialog::FileDialog::new()
            .set_title(crate::i18n::tr(
                ctx,
                "Export clickable link rules",
                "导出可点击链接规则",
            ))
            .add_filter("JSON", &["json"])
            .set_file_name("mistterm-display-link-rules.json")
            .save_file()
        else {
            return;
        };
        match std::fs::write(&dest, store.export_json()) {
            Ok(()) => self.set_status(match crate::i18n::language(ctx) {
                crate::i18n::UiLanguage::Zh => format!("已导出 {}", dest.display()),
                crate::i18n::UiLanguage::En => format!("Exported {}", dest.display()),
            }),
            Err(err) => self.set_error(format!(
                "{}{err}",
                crate::i18n::tr(ctx, "Export failed: ", "导出失败: ")
            )),
        }
    }

    fn import_link_json(&mut self, ctx: &egui::Context, store: &DisplayLinkStore) {
        self.confirm_reset = false;
        let Some(src) = crate::ui::file_dialog::FileDialog::new()
            .set_title(crate::i18n::tr(
                ctx,
                "Import clickable link rules",
                "导入可点击链接规则",
            ))
            .add_filter("JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        let text = match std::fs::read_to_string(&src) {
            Ok(text) => text,
            Err(err) => {
                self.set_error(format!(
                    "{}{err}",
                    crate::i18n::tr(ctx, "Could not read file: ", "无法读取文件: ")
                ));
                return;
            }
        };
        match store.import_json(&text) {
            Ok(report) => {
                self.link_creating = false;
                self.link_selected_id = None;
                self.ensure_link_selection(store);
                if let Some(err) = store.last_save_error() {
                    self.set_error(save_failed(ctx, &err));
                } else {
                    self.set_status(link_import_status(ctx, &report));
                }
            }
            Err(err) => self.set_error(explain_link_rule_error(ctx, &err)),
        }
    }
}

fn rule_list_label(ctx: &egui::Context, rule: &OutputTriggerRule) -> String {
    let (title, _) = crate::i18n::builtin_rules::builtin_copy(ctx, &rule.id, "");
    let primary = if title != rule.id && !title.is_empty() {
        truncate_chars(&title, 42)
    } else {
        truncate_chars(&rule.pattern, 42)
    };
    format!(
        "{:>3}  {}  {}",
        rule.priority,
        severity_label(ctx, rule.severity),
        primary
    )
}

fn cmd_rule_list_label(ctx: &egui::Context, rule: &crate::core::cmd_audit::CmdAuditRule) -> String {
    let pattern = truncate_chars(&rule.pattern, 36);
    let name = if rule.name.trim().is_empty() {
        String::new()
    } else {
        format!("{} · ", truncate_chars(rule.name.trim(), 20))
    };
    format!(
        "{:>3}  {}{} {}",
        rule.priority,
        name,
        cmd_action_label(ctx, &rule.action),
        pattern
    )
}

fn cmd_match_type_label(ctx: &egui::Context, mt: &str) -> String {
    match mt {
        "prefix" => crate::i18n::tr(ctx, "Plain text (prefix)", "普通文本（前缀）").to_string(),
        "contains" => crate::i18n::tr(ctx, "Plain text (contains)", "普通文本（包含）").to_string(),
        "exact" => crate::i18n::tr(ctx, "Plain text (exact)", "普通文本（完全匹配）").to_string(),
        _ => crate::i18n::tr(ctx, "Regex", "正则").to_string(),
    }
}

fn cmd_action_label(ctx: &egui::Context, action: &str) -> String {
    match action {
        "block" => crate::i18n::tr(ctx, "Block", "拦截").to_string(),
        "confirm" => crate::i18n::tr(ctx, "Confirm", "需确认").to_string(),
        "alert" => crate::i18n::tr(ctx, "Alert", "告警放行").to_string(),
        "allow" => crate::i18n::tr(ctx, "Allow", "直接放行").to_string(),
        other => other.to_string(),
    }
}

fn live_cmd_pattern_error(ctx: &egui::Context, pattern: &str, match_type: &str) -> Option<String> {
    if pattern.trim().is_empty() {
        return None;
    }
    let zh = crate::i18n::language(ctx) == crate::i18n::UiLanguage::Zh;
    match crate::core::cmd_audit_personal::check_pattern_for_ui(pattern, match_type) {
        Ok(()) => None,
        Err(err) => Some(err.explain(zh)),
    }
}

fn link_rule_list_label(ctx: &egui::Context, rule: &DisplayLinkRule) -> String {
    // #565：列表行统一为「优先级  类别  名称」，不再单独显示「点击动作」——
    // 内置规则的标题本身就描述了动作（如「在浏览器打开链接」），两段并排
    // 意思重复。动作仍在右侧编辑区的「点击动作」下拉里完整显示。
    let (title, _) = crate::i18n::builtin_rules::builtin_copy(ctx, &rule.id, "");
    let name = if title != rule.id && !title.is_empty() {
        // 内置规则：名称 = 内置标题（文字不改）。
        truncate_chars(&title, 36)
    } else {
        // 个人规则：名称 =「点击动作 · 匹配内容（截断）」，仍能看出点击后做什么。
        let action = link_action_label(ctx, &rule.action);
        format!(
            "{} · {}",
            action,
            truncate_chars(&rule.pattern, 36)
        )
    };
    format!(
        "{:>3}  {}  {}",
        rule.priority,
        link_category_label(ctx, &rule.category),
        name
    )
}

fn link_category_label(ctx: &egui::Context, category: &str) -> String {
    match category {
        "url" => crate::i18n::tr(ctx, "URL", "URL").to_string(),
        "errno" => crate::i18n::tr(ctx, "Error code", "错误码").to_string(),
        "ip" => crate::i18n::tr(ctx, "IP", "IP").to_string(),
        "path" => crate::i18n::tr(ctx, "Path", "路径").to_string(),
        other => other.to_string(),
    }
}

fn link_action_label(ctx: &egui::Context, action: &str) -> String {
    match action {
        "sftp-open" => {
            crate::i18n::tr(ctx, "Open in SFTP", "在 SFTP 打开").to_string()
        }
        "runbook-recall" => {
            crate::i18n::tr(ctx, "Recall runbook", "打开错误路径说明").to_string()
        }
        "copy-or-connect" => {
            crate::i18n::tr(ctx, "Copy / connect", "复制 / 连接").to_string()
        }
        "browser-open" => {
            crate::i18n::tr(ctx, "Open in browser", "在浏览器打开").to_string()
        }
        other => other.to_string(),
    }
}

fn live_link_pattern_error(ctx: &egui::Context, pattern: &str) -> Option<String> {
    if pattern.trim().is_empty() {
        return None;
    }
    match check_link_pattern(pattern) {
        Ok(()) => None,
        Err(LinkRuleError::EmptyPattern) => None,
        Err(err) => Some(explain_link_rule_error(ctx, &err)),
    }
}

fn explain_link_rule_error(ctx: &egui::Context, err: &LinkRuleError) -> String {
    match err {
        LinkRuleError::EmptyPattern => crate::i18n::tr(
            ctx,
            "Enter a regular expression. Nothing was saved.",
            "请填写正则表达式。没有保存。",
        )
        .to_string(),
        LinkRuleError::PatternTooLong => crate::i18n::tr(
            ctx,
            "That pattern is too long. Nothing was saved.",
            "这条正则太长。没有保存。",
        )
        .to_string(),
        LinkRuleError::InvalidRegex(message) => format!(
            "{} {message}",
            crate::i18n::tr(
                ctx,
                "Invalid regular expression. Nothing was saved:",
                "正则表达式无效，没有保存:",
            )
        ),
        LinkRuleError::NotFound => {
            crate::i18n::tr(ctx, "That rule no longer exists.", "这条规则已经不在了。").to_string()
        }
        LinkRuleError::TooMany => {
            crate::i18n::tr(ctx, "The rule list is full (64).", "规则已满 (最多 64 条).")
                .to_string()
        }
        LinkRuleError::EmptyId => {
            crate::i18n::tr(ctx, "Rule id is empty.", "规则 ID 为空。").to_string()
        }
        LinkRuleError::IdTooLong => {
            crate::i18n::tr(ctx, "Rule id is too long.", "规则 ID 太长。").to_string()
        }
        LinkRuleError::BadAction => crate::i18n::tr(
            ctx,
            "Unknown click action. Use sftp-open, runbook-recall, copy-or-connect, or browser-open.",
            "无法识别的点击动作。请用 sftp-open, runbook-recall, copy-or-connect 或 browser-open.",
        )
        .to_string(),
        LinkRuleError::EmptyFile => crate::i18n::tr(
            ctx,
            "That file has no rules. Current rules were not changed.",
            "文件里没有规则。当前规则没有改动。",
        )
        .to_string(),
        LinkRuleError::InvalidFile(message) => format!(
            "{} {message}",
            crate::i18n::tr(
                ctx,
                "Could not import that file. Current rules were not changed:",
                "无法导入这个文件，当前规则没有改动:",
            )
        ),
    }
}

fn link_import_status(ctx: &egui::Context, report: &LinkImportReport) -> String {
    let mut parts = vec![match crate::i18n::language(ctx) {
        crate::i18n::UiLanguage::Zh => {
            format!("已导入 {} 条，终端重绘即生效。", report.imported)
        }
        crate::i18n::UiLanguage::En => format!(
            "Imported {} rules. Takes effect on the next redrawn screen.",
            report.imported
        ),
    }];
    if !report.invalid_pattern_ids.is_empty() {
        parts.push(match crate::i18n::language(ctx) {
            crate::i18n::UiLanguage::Zh => format!(
                "这些规则正则无效，已保留但不会命中: {}",
                report.invalid_pattern_ids.join(", ")
            ),
            crate::i18n::UiLanguage::En => format!(
                "These rules have an invalid pattern and will not match: {}",
                report.invalid_pattern_ids.join(", ")
            ),
        });
    }
    if !report.skipped.is_empty() {
        let shown: Vec<&str> = report.skipped.iter().take(3).map(String::as_str).collect();
        parts.push(match crate::i18n::language(ctx) {
            crate::i18n::UiLanguage::Zh => format!("已跳过: {}", shown.join("; ")),
            crate::i18n::UiLanguage::En => format!("Skipped: {}", shown.join("; ")),
        });
    }
    parts.join(" ")
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.replace('\n', " ");
    }
    let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", head.replace('\n', " "))
}

/// #283：计数旁的可读说明，数值随规则条数变化。
fn rule_count_label(ctx: &egui::Context, used: usize, max: usize) -> String {
    match crate::i18n::language(ctx) {
        crate::i18n::UiLanguage::Zh => format!("已用 {used} 条 / 上限 {max} 条"),
        crate::i18n::UiLanguage::En => format!("{used} used / {max} max"),
    }
}

/// #283：规则分区背景块，用于区分个人 / 内置 / 团队。
fn rule_section_frame(theme: &Theme, fill: egui::Color32) -> egui::Frame {
    egui::Frame::NONE
        .fill(fill)
        .corner_radius(theme.radius_search_input())
        .inner_margin(crate::ui::layout_util::content_inset_margin())
}

/// #283：把简单/高级偏好落到表单缓冲。返回是否真的切了模式。
/// 简单→高级：关键词合成正则；高级→简单：仅纯字面量并列可回填关键词。
fn apply_simple_mode_preference(
    simple: &mut bool,
    keywords: &mut String,
    pattern: &mut String,
    want_simple: bool,
) -> bool {
    if want_simple == *simple {
        return false;
    }
    if want_simple {
        // 高级 → 简单：只有纯字面量并列的正则能回到关键词，其余保留在正则缓冲里。
        if let Some(converted) = pattern_to_keywords(pattern) {
            *keywords = converted;
        }
    } else if !keywords.trim().is_empty() {
        // 简单 → 高级：把关键词列表转成等价正则，便于继续细调。
        *pattern = keywords_to_pattern(keywords);
    }
    *simple = want_simple;
    true
}

/// #283：简单 / 高级模式切换。简单模式用关键词列表，高级模式直接写正则。
/// 使用 chrome 胶囊分段（显式 click pick），避免本地 bool + selectable_value 在
/// 透明 inactive / selection=文本拖选色 下「看起来能点、状态不落库」。
fn paint_simple_mode_switch(
    ui: &mut egui::Ui,
    theme: &Theme,
    ctx: &egui::Context,
    id_salt: &str,
    simple: &mut bool,
    keywords: &mut String,
    pattern: &mut String,
) {
    let simple_label = crate::i18n::tr(ctx, "Simple mode", "简单模式");
    let advanced_label = crate::i18n::tr(ctx, "Advanced mode", "高级模式");
    let items = [("simple", simple_label), ("advanced", advanced_label)];
    let active = if *simple { "simple" } else { "advanced" };
    ui.push_id(id_salt, |ui| {
        if let Some(picked) =
            crate::ui::chrome::segmented_control_row(ui, theme, &items, active, None)
        {
            let want_simple = picked == "simple";
            apply_simple_mode_preference(simple, keywords, pattern, want_simple);
        }
    });
    ui.label(
        egui::RichText::new(if *simple {
            crate::i18n::tr(
                ctx,
                "Simple mode treats each keyword as plain text; any one of them matching is enough.",
                "简单模式把每个关键词当普通文本，命中任意一个即可。",
            )
        } else {
            crate::i18n::tr(
                ctx,
                "Advanced mode uses a regular expression. Switching to simple keeps plain keywords only.",
                "高级模式直接写正则；切到简单模式只保留纯关键词。",
            )
        })
        .size(theme.font_size_caption())
        .color(theme.text_tertiary()),
    );
}

/// 关键词列表 → 「任一命中」等价正则。逗号 / 中文逗号 / 换行分隔，字面量整体转义。
fn keywords_to_pattern(keywords: &str) -> String {
    let parts: Vec<String> = keywords
        .split(|c: char| c == ',' || c == '，' || c == '\n' || c == '\r')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(regex::escape)
        .collect();
    match parts.len() {
        0 => String::new(),
        1 => parts[0].clone(),
        _ => format!("(?:{})", parts.join("|")),
    }
}

/// 反向：纯字面量并列的正则 → 关键词列表；复杂正则返回 `None`（留在高级模式）。
fn pattern_to_keywords(pattern: &str) -> Option<String> {
    let body = match pattern.strip_prefix("(?:") {
        Some(rest) => rest.strip_suffix(')')?,
        None => pattern,
    };
    let mut keywords = Vec::new();
    for token in split_alternation(body)? {
        let literal = literal_token(&token)?;
        if literal.is_empty() {
            return None;
        }
        keywords.push(literal);
    }
    if keywords.is_empty() {
        None
    } else {
        Some(keywords.join("\n"))
    }
}

/// 按顶层 `|` 拆分，`\|` 保持为一个转义字符。
fn split_alternation(body: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for c in body.chars() {
        if escaped {
            current.push('\\');
            current.push(c);
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '|' => tokens.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    if escaped {
        return None;
    }
    tokens.push(current);
    Some(tokens)
}

/// 只有「普通字符 + 可还原的转义」才算字面量；出现正则元字符就放弃反向转换。
fn literal_token(token: &str) -> Option<String> {
    const ESCAPABLE: &str = "\\\\.+*?()|[]{}^$#&-~";
    let mut out = String::new();
    let mut chars = token.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            let escaped = chars.next()?;
            if !ESCAPABLE.contains(escaped) {
                return None;
            }
            out.push(escaped);
        } else if ".*+?()[]{}|^$".contains(c) {
            return None;
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn is_builtin_trigger_rule(id: &str) -> bool {
    crate::modules::output_trigger::builtin_rules()
        .iter()
        .any(|rule| rule.id == id)
}

fn is_builtin_link_rule(id: &str) -> bool {
    crate::modules::display_link::builtin_link_rules()
        .iter()
        .any(|rule| rule.id == id)
}

fn severity_label(ctx: &egui::Context, severity: TriggerSeverity) -> &'static str {
    match severity {
        TriggerSeverity::Error => crate::i18n::tr(ctx, "Error", "错误"),
        TriggerSeverity::Warn => crate::i18n::tr(ctx, "Warning", "警告"),
        TriggerSeverity::Success => crate::i18n::tr(ctx, "Success", "成功"),
        TriggerSeverity::Info => crate::i18n::tr(ctx, "Info", "提示"),
    }
}

fn action_label(ctx: &egui::Context, action: TriggerAction) -> &'static str {
    match action {
        TriggerAction::Notify => crate::i18n::tr(ctx, "Notification (toast)", "弹出通知"),
    }
}

fn live_pattern_error(ctx: &egui::Context, pattern: &str) -> Option<String> {
    if pattern.trim().is_empty() {
        return None;
    }
    match check_pattern(pattern) {
        Ok(()) => None,
        Err(RuleError::EmptyPattern) => None,
        Err(err) => Some(explain_rule_error(ctx, &err)),
    }
}

fn explain_rule_error(ctx: &egui::Context, err: &RuleError) -> String {
    match err {
        RuleError::EmptyPattern => crate::i18n::tr(
            ctx,
            "Enter a regular expression. Nothing was saved.",
            "请填写正则表达式。没有保存。",
        )
        .to_string(),
        RuleError::PatternTooLong => crate::i18n::tr(
            ctx,
            "That pattern is too long. Nothing was saved.",
            "这条正则太长。没有保存。",
        )
        .to_string(),
        RuleError::InvalidRegex(message) => format!(
            "{} {message}",
            crate::i18n::tr(
                ctx,
                "Invalid regular expression. Nothing was saved:",
                "正则表达式无效，没有保存:",
            )
        ),
        RuleError::NotFound => {
            crate::i18n::tr(ctx, "That rule no longer exists.", "这条规则已经不在了。").to_string()
        }
        RuleError::TooMany => {
            crate::i18n::tr(ctx, "The rule list is full (64).", "规则已满 (最多 64 条).")
                .to_string()
        }
        RuleError::EmptyId => {
            crate::i18n::tr(ctx, "Rule id is empty.", "规则 ID 为空。").to_string()
        }
        RuleError::IdTooLong => {
            crate::i18n::tr(ctx, "Rule id is too long.", "规则 ID 太长。").to_string()
        }
        RuleError::BadSeverity => crate::i18n::tr(
            ctx,
            "Unknown severity. Use error, warn, success, or info.",
            "无法识别的严重级别。请用 error, warn, success 或 info.",
        )
        .to_string(),
        RuleError::BadAction => crate::i18n::tr(
            ctx,
            "Unknown notify action. Use notify.",
            "无法识别的通知动作。请用 notify.",
        )
        .to_string(),
        RuleError::EmptyFile => crate::i18n::tr(
            ctx,
            "That file has no rules. Current rules were not changed.",
            "文件里没有规则。当前规则没有改动。",
        )
        .to_string(),
        RuleError::InvalidFile(message) => format!(
            "{} {message}",
            crate::i18n::tr(
                ctx,
                "Could not import that file. Current rules were not changed:",
                "无法导入这个文件，当前规则没有改动:",
            )
        ),
    }
}

fn save_failed(ctx: &egui::Context, err: &str) -> String {
    format!(
        "{} {err}",
        crate::i18n::tr(
            ctx,
            "The change is active in this session, but it could not be written to the config file:",
            "这次运行里已经生效，但没能写入配置文件:",
        )
    )
}

fn import_status(ctx: &egui::Context, report: &ImportReport) -> String {
    let mut parts = vec![match crate::i18n::language(ctx) {
        crate::i18n::UiLanguage::Zh => {
            format!("已导入 {} 条，下一行输出立即生效。", report.imported)
        }
        crate::i18n::UiLanguage::En => format!(
            "Imported {} rules. Takes effect on the next output line.",
            report.imported
        ),
    }];
    if !report.invalid_pattern_ids.is_empty() {
        parts.push(match crate::i18n::language(ctx) {
            crate::i18n::UiLanguage::Zh => format!(
                "这些规则正则无效，已保留但不会命中: {}",
                report.invalid_pattern_ids.join(", ")
            ),
            crate::i18n::UiLanguage::En => format!(
                "These rules have an invalid pattern and will not match: {}",
                report.invalid_pattern_ids.join(", ")
            ),
        });
    }
    if !report.skipped.is_empty() {
        let shown: Vec<&str> = report.skipped.iter().take(3).map(String::as_str).collect();
        parts.push(match crate::i18n::language(ctx) {
            crate::i18n::UiLanguage::Zh => format!("已跳过: {}", shown.join("; ")),
            crate::i18n::UiLanguage::En => format!("Skipped: {}", shown.join("; ")),
        });
    }
    parts.join(" ")
}

/// #539 本地命令检查个人规则：匹配方式 / 动作一行的几何，供布局单测使用。
#[derive(Clone, Copy, Debug)]
struct CmdMatchActionRowRects {
    match_label: egui::Rect,
    action_label: egui::Rect,
    action_hint: egui::Rect,
    match_combo: egui::Rect,
    action_combo: egui::Rect,
    enabled: egui::Rect,
}

struct CmdMatchActionRowPaint {
    rects: CmdMatchActionRowRects,
    enabled_changed: bool,
}

/// 按锁定结构画「匹配方式 / 动作 / 启用」：
/// 两个标签同一行；「命中后怎么做」在动作标签下、下拉上；
/// 两个下拉同一行且同高；「启用」在动作下拉右侧，与两个下拉垂直居中。
fn paint_cmd_match_action_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    ctx: &egui::Context,
    match_type: &mut String,
    action: &mut String,
    enabled: &mut bool,
    combo_w: f32,
) -> CmdMatchActionRowPaint {
    let combo_w = combo_w.max(48.0);
    let match_label_text = crate::i18n::tr(ctx, "Match mode", "匹配方式");
    let action_label_text = crate::i18n::tr(ctx, "Action", "动作");
    let hint_text = crate::i18n::tr(ctx, "What to do on match", "命中后怎么做");
    let enabled_text = crate::i18n::tr(ctx, "Enabled", "启用");

    let col_h = ui
        .spacing()
        .interact_size
        .y
        .max(theme.font_size_form_label() + 4.0);

    let mut match_label = egui::Rect::NOTHING;
    let mut action_label = egui::Rect::NOTHING;
    ui.horizontal(|ui| {
        match_label = ui
            .allocate_ui(egui::vec2(combo_w, col_h), |ui| {
                ui.set_width(combo_w);
                ui.add(
                    egui::Label::new(crate::ui::chrome::rich_form_label(theme, &match_label_text))
                        .selectable(false),
                )
                .rect
            })
            .inner;
        action_label = ui
            .add(
                egui::Label::new(crate::ui::chrome::rich_form_label(
                    theme,
                    &action_label_text,
                ))
                .selectable(false),
            )
            .rect;
    });

    let mut action_hint = egui::Rect::NOTHING;
    ui.horizontal(|ui| {
        // 与标签行、下拉行同一列宽，保留 horizontal 的 item_spacing。
        ui.allocate_exact_size(egui::vec2(combo_w, 1.0), egui::Sense::hover());
        action_hint = ui
            .label(
                egui::RichText::new(hint_text)
                    .size(theme.font_size_caption())
                    .color(theme.text_tertiary()),
            )
            .rect;
    });

    let mut match_combo = egui::Rect::NOTHING;
    let mut action_combo = egui::Rect::NOTHING;
    let mut enabled_rect = egui::Rect::NOTHING;
    let mut enabled_changed = false;
    // horizontal 默认垂直居中，保证「启用」与两个同高下拉对齐。
    ui.horizontal(|ui| {
        let selected = cmd_match_type_label(ctx, match_type);
        match_combo = crate::ui::chrome::form_combo(
            ui,
            theme,
            "cmd_rule_match_type",
            selected,
            combo_w,
            |ui| {
                for mt in ["regex", "prefix", "contains", "exact"] {
                    ui.selectable_value(match_type, mt.to_string(), cmd_match_type_label(ctx, mt));
                }
            },
        )
        .response
        .rect;
        let selected = cmd_action_label(ctx, action);
        action_combo =
            crate::ui::chrome::form_combo(ui, theme, "cmd_rule_action", selected, combo_w, |ui| {
                for value in ["block", "confirm", "alert", "allow"] {
                    ui.selectable_value(action, value.to_string(), cmd_action_label(ctx, value));
                }
            })
            .response
            .rect;
        let response = crate::ui::chrome::form_checkbox(ui, theme, enabled, enabled_text);
        enabled_changed = response.changed();
        enabled_rect = response.rect;
    });

    CmdMatchActionRowPaint {
        rects: CmdMatchActionRowRects {
            match_label,
            action_label,
            action_hint,
            match_combo,
            action_combo,
            enabled: enabled_rect,
        },
        enabled_changed,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apply_simple_mode_preference, keywords_to_pattern, pattern_to_keywords, truncate_chars,
        link_rule_list_label,
    };
    use crate::modules::display_link::DisplayLinkRule;

    #[test]
    fn keywords_round_trip_single_and_multi() {
        assert_eq!(keywords_to_pattern("ERROR"), "ERROR");
        assert_eq!(
            keywords_to_pattern("ERROR, 失败\ntimeout"),
            "(?:ERROR|失败|timeout)"
        );
        assert_eq!(
            pattern_to_keywords("(?:ERROR|失败|timeout)").as_deref(),
            Some("ERROR\n失败\ntimeout")
        );
        assert_eq!(pattern_to_keywords(r"err\d+"), None);
    }

    #[test]
    fn switching_simple_to_advanced_writes_pattern_and_flips_flag() {
        let mut simple = true;
        let mut keywords = String::from("ERROR, timeout");
        let mut pattern = String::new();
        assert!(apply_simple_mode_preference(
            &mut simple,
            &mut keywords,
            &mut pattern,
            false
        ));
        assert!(!simple);
        assert_eq!(pattern, "(?:ERROR|timeout)");
        // 再点一次高级：不应反复改写。
        assert!(!apply_simple_mode_preference(
            &mut simple,
            &mut keywords,
            &mut pattern,
            false
        ));
    }

    #[test]
    fn switching_advanced_to_simple_backfills_literal_alternation() {
        let mut simple = false;
        let mut keywords = String::new();
        let mut pattern = String::from("(?:foo|bar)");
        assert!(apply_simple_mode_preference(
            &mut simple,
            &mut keywords,
            &mut pattern,
            true
        ));
        assert!(simple);
        assert_eq!(keywords, "foo\nbar");
    }

    #[test]
    fn empty_keywords_still_enter_advanced_mode() {
        // 新建规则：关键词为空时点「高级模式」也必须切到正则表单。
        let mut simple = true;
        let mut keywords = String::new();
        let mut pattern = String::new();
        assert!(apply_simple_mode_preference(
            &mut simple,
            &mut keywords,
            &mut pattern,
            false
        ));
        assert!(!simple);
        assert!(pattern.is_empty());
    }

    fn raw_input() -> egui::RawInput {
        let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1280.0, 800.0));
        let mut input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        if let Some(vp) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
            vp.inner_rect = Some(screen);
            vp.native_pixels_per_point = Some(1.0);
        }
        input
    }

    fn run_pass_and_drop_textures(ctx: &egui::Context, f: impl FnMut(&egui::Context)) {
        let mut output = ctx.run_pass(raw_input(), f);
        output.textures_delta.clear();
    }

    fn ctx_with_ui_fonts(lang: crate::i18n::UiLanguage) -> egui::Context {
        let ctx = egui::Context::default();
        let _ = crate::platform::configure_egui_fonts(
            &ctx,
            crate::platform::TerminalFontPreset::Default,
        );
        crate::i18n::set_language(&ctx, lang);
        run_pass_and_drop_textures(&ctx, |_| {});
        ctx
    }

    fn paint_row_rects(
        lang: crate::i18n::UiLanguage,
        editor_width: f32,
    ) -> super::CmdMatchActionRowRects {
        let ctx = ctx_with_ui_fonts(lang);
        let theme = crate::ui::theme::Theme::dark();
        let combo_w = (editor_width * 0.3).clamp(110.0, 190.0);
        let mut match_type = "regex".to_string();
        let mut action = "confirm".to_string();
        let mut enabled = true;
        let mut rects = None;
        run_pass_and_drop_textures(&ctx, |ctx| {
            ctx.root_ui(|root| {
                egui::CentralPanel::default().show(root, |ui| {
                    ui.set_width(editor_width.max(280.0));
                    rects = Some(
                        super::paint_cmd_match_action_row(
                            ui,
                            &theme,
                            ctx,
                            &mut match_type,
                            &mut action,
                            &mut enabled,
                            combo_w,
                        )
                        .rects,
                    );
                });
            });
        });
        rects.expect("row must paint")
    }

    fn assert_cmd_match_action_row(lang: crate::i18n::UiLanguage, editor_width: f32) {
        let r = paint_row_rects(lang, editor_width);
        let same_row = 1.5;
        assert!(
            (r.match_label.top() - r.action_label.top()).abs() < same_row,
            "{lang:?} labels must share a row: match={} action={}",
            r.match_label,
            r.action_label
        );
        assert!(
            (r.match_combo.top() - r.action_combo.top()).abs() < same_row,
            "{lang:?} combos must share a row: match={} action={}",
            r.match_combo,
            r.action_combo
        );
        assert!(
            (r.match_combo.height() - r.action_combo.height()).abs() < 1.0,
            "{lang:?} combos must be the same height: {} vs {}",
            r.match_combo.height(),
            r.action_combo.height()
        );
        assert!(
            r.action_hint.top() + 0.5 >= r.action_label.bottom(),
            "{lang:?} hint must sit below the action label: hint={} label={}",
            r.action_hint,
            r.action_label
        );
        assert!(
            r.action_hint.bottom() <= r.action_combo.top() + 0.5,
            "{lang:?} hint must sit above the action combo: hint={} combo={}",
            r.action_hint,
            r.action_combo
        );
        assert!(
            r.enabled.top() + 0.5 >= r.action_hint.bottom(),
            "{lang:?} Enabled must not share the hint row: enabled={} hint={}",
            r.enabled,
            r.action_hint
        );
        assert!(
            r.enabled.left() + 0.5 >= r.action_combo.right(),
            "{lang:?} Enabled must sit to the right of the action combo: enabled={} combo={}",
            r.enabled,
            r.action_combo
        );
        assert!(
            (r.enabled.center().y - r.action_combo.center().y).abs() < 2.0,
            "{lang:?} Enabled must be vertically centered with the combos: enabled={} combo={}",
            r.enabled,
            r.action_combo
        );
        assert!(
            (r.enabled.center().y - r.match_combo.center().y).abs() < 2.0,
            "{lang:?} Enabled must be vertically centered with the match combo: enabled={} combo={}",
            r.enabled,
            r.match_combo
        );
        assert!(
            (r.match_label.left() - r.match_combo.left()).abs() < 2.0,
            "{lang:?} match label should align with its combo: label={} combo={}",
            r.match_label,
            r.match_combo
        );
        assert!(
            (r.action_label.left() - r.action_combo.left()).abs() < 2.0,
            "{lang:?} action label should align with its combo: label={} combo={}",
            r.action_label,
            r.action_combo
        );
        assert!(
            (r.action_hint.left() - r.action_combo.left()).abs() < 2.0,
            "{lang:?} hint should align with the action combo: hint={} combo={}",
            r.action_hint,
            r.action_combo
        );
    }

    #[test]
    fn cmd_match_action_row_aligns_labels_combos_and_enabled() {
        for lang in [crate::i18n::UiLanguage::Zh, crate::i18n::UiLanguage::En] {
            for width in [280.0, 360.0, 520.0] {
                assert_cmd_match_action_row(lang, width);
            }
        }
    }

    /// #551 回归：可点击链接列表的标题「打开错误路径说明」不得被截断到
    /// 只剩「打开错误路径说」；label 组装层不得引入额外的字符级省略。
    #[test]
    fn link_list_title_keeps_full_runbook_label() {
        let zh = crate::i18n::Locale {
            lang: crate::i18n::UiLanguage::Zh,
        };
        let title = zh.tr("Recall runbook", "打开错误路径说明");
        assert_eq!(title, "打开错误路径说明");
        let truncated = truncate_chars(&title, 36);
        assert_eq!(truncated, title, "短标题不应被省略: {truncated}");
        // runbook 规则 20 的标题以「说明」结尾，不能出现半个词。
        assert!(!truncated.ends_with("说"), "标题末字被裁掉: {truncated}");
    }

    /// #551 回归：左列表分栏占比不低于 0.44，保证中英文长标题完整可见。
    #[test]
    fn link_list_pane_ratio_leaves_room_for_titles() {
        let source = include_str!("rule_manager_dialog.rs");
        let occurrence = source
            .find("let list_w = content_w * 0.44;")
            .expect("可点击链接列表占比必须 ≥ 0.44");
        let _ = occurrence;
    }

    fn link_rule(id: &str, pattern: &str, category: &str, action: &str, priority: u8) -> DisplayLinkRule {
        DisplayLinkRule {
            id: id.to_string(),
            pattern: pattern.to_string(),
            category: category.to_string(),
            action: action.to_string(),
            enabled: true,
            priority,
            pattern_error: None,
        }
    }

    /// #565：内置规则列表行 =「优先级  类别  内置标题」，不再单独显示
    /// 「点击动作」（动作和标题意思重复）。中英文锁定文案逐条断言。
    #[test]
    fn link_rule_list_builtin_rows_show_title_without_action() {
        let ctx = egui::Context::default();
        // link_rule_list_label 只读 ctx 语言，不需要字体。
        crate::i18n::set_language(&ctx, crate::i18n::UiLanguage::Zh);
        assert_eq!(
            link_rule_list_label(
                &ctx,
                &link_rule("DL-URL-001", r"^https?://", "url", "browser-open", 10)
            ),
            " 10  URL  在浏览器打开链接",
        );
        assert_eq!(
            link_rule_list_label(
                &ctx,
                &link_rule("DL-ERR-001", r"\berrno", "errno", "runbook-recall", 20)
            ),
            " 20  错误码  打开错误路径说明",
        );
        assert_eq!(
            link_rule_list_label(
                &ctx,
                &link_rule("DL-IPV4-001", "ipv4", "ip", "copy-or-connect", 30)
            ),
            " 30  IP  IPv4 地址",
        );
        assert_eq!(
            link_rule_list_label(
                &ctx,
                &link_rule("DL-PATH-001", "path", "path", "sftp-open", 40)
            ),
            " 40  路径  本地路径",
        );

        crate::i18n::set_language(&ctx, crate::i18n::UiLanguage::En);
        assert_eq!(
            link_rule_list_label(
                &ctx,
                &link_rule("DL-URL-001", r"^https?://", "url", "browser-open", 10)
            ),
            " 10  URL  Open link in browser",
        );
        assert_eq!(
            link_rule_list_label(
                &ctx,
                &link_rule("DL-ERR-001", r"\berrno", "errno", "runbook-recall", 20)
            ),
            " 20  Error code  Open error-path help",
        );
        assert_eq!(
            link_rule_list_label(
                &ctx,
                &link_rule("DL-IPV4-001", "ipv4", "ip", "copy-or-connect", 30)
            ),
            " 30  IP  IPv4 address",
        );
        assert_eq!(
            link_rule_list_label(
                &ctx,
                &link_rule("DL-PATH-001", "path", "path", "sftp-open", 40)
            ),
            " 40  Path  Local path",
        );
    }

    /// #565：个人规则（无内置标题）列表行 =「优先级  类别  点击动作 · 匹配内容」，
    /// 截断沿用 36 字符。
    #[test]
    fn link_rule_list_personal_row_shows_action_and_pattern() {
        let ctx = egui::Context::default();
        crate::i18n::set_language(&ctx, crate::i18n::UiLanguage::Zh);
        let mut personal = link_rule(
            "DL-USER-abcdef01",
            r"^https?://example\.com/some/very/long/pattern/beyond",
            "url",
            "browser-open",
            50,
        );
        assert_eq!(
            link_rule_list_label(&ctx, &personal),
            " 50  URL  在浏览器打开 · ^https?://example\\.com/some/very/lo…",
        );
        // 短匹配内容不截断。
        personal.pattern = "^example".to_string();
        assert_eq!(
            link_rule_list_label(&ctx, &personal),
            " 50  URL  在浏览器打开 · ^example",
        );

        crate::i18n::set_language(&ctx, crate::i18n::UiLanguage::En);
        personal.pattern = "^example".to_string();
        assert_eq!(
            link_rule_list_label(&ctx, &personal),
            " 50  URL  Open in browser · ^example",
        );
    }
}
