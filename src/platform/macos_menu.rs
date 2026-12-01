//! macOS 系统菜单栏（NSMenu），通过 [muda](https://github.com/tauri-apps/muda) 接入。
//!
//! - **Mist**：应用级
//! - **终端**：会话与连接
//! - **编辑**：终端剪贴板 + 搜索（无系统预置复制/粘贴，避免重复项）
//! - **视图**：布局、右侧面板、主题
//! - **团队**：登录、成员、云端同步
//! - **工具**：片段与发送、历史、自动化规则、账号与数据（四段）
//! - **帮助**：内嵌文档与关于

use super::macos_app_name::APP_DISPLAY_NAME;
use crate::core::fragment_shortcuts::{
    macos_key_equivalent_spec, FragmentShortcut, FragmentShortcutStore,
};
use crate::i18n::{menu, UiLanguage};
use muda::{
    accelerator::{Accelerator, Code, Modifiers},
    CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEventModifierFlags, NSMenu, NSMenuItem};
use objc2_foundation::NSString;

/// 隐藏子菜单里预先放好的片段快捷键槽位。每条已保存快捷键占用一槽。
const FRAGMENT_SHORTCUT_SLOT_COUNT: usize = 48;
const FRAGMENT_SHORTCUT_SLOT_PREFIX: &str = "mistterm.fragment.shortcut.slot.";
/// 零宽空格：隐藏子菜单 / 槽位的内部标题，不新增用户可见文案。
const FRAGMENT_SHORTCUT_HIDDEN_TITLE: &str = "\u{200B}";

/// 系统菜单项激活后映射的动作（由 `MistTermApp` 执行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacMenuAction {
    ImportSsh,
    ImportForeign,
    NewSession,
    NewTab,
    LocalShell,
    SplitHorizontal,
    SplitVertical,
    MergeSplit,
    ToggleBroadcast,
    Preferences,
    CloseTab,
    DisconnectSsh,
    ReconnectTab,
    Quit,
    CopyTerminal,
    PasteToTerminal,
    SelectAllTerminal,
    TerminalSearch,
    ToggleSidebar,
    ToggleActivityRail,
    ToggleMaximize,
    ToggleSftp,
    ToggleFragmentSidebar,
    ToggleMonitorPanel,
    Theme(usize),
    FragmentLibrary,
    QuickFragmentSelector,
    SendSequences,
    RuleManager,
    CommandHistory,
    PasteHistory,
    BatchExec,
    CredentialPanel,
    TeamAccount,
    TeamMembers,
    CloudSync,
    SessionLogBrowser,
    HelpUserGuide,
    HelpOnlineDocs,
    HelpShortcuts,
    AskKnowledge,
    AuditTimeline,
    InstallAuditAgent,
    HelpReportIssue,
    OpenCrashReports,
    OpenHangReports,
    About,
    CheckForUpdates,
}

/// 持有 muda 菜单句柄与条目 id，供事件分发与状态同步。
pub struct NativeAppMenu {
    _root: Menu,
    _terminal_menu: Submenu,
    _edit_menu: Submenu,
    _view_menu: Submenu,
    _team_menu: Submenu,
    _tools_menu: Submenu,
    _help_menu: Submenu,
    about: MenuItem,
    check_updates: MenuItem,
    preferences: MenuItem,
    quit: MenuItem,
    new_session: MenuItem,
    new_tab: MenuItem,
    local_shell: MenuItem,
    split_horizontal: MenuItem,
    split_vertical: MenuItem,
    merge_split: MenuItem,
    broadcast_input: MenuItem,
    import_ssh: MenuItem,
    import_foreign: MenuItem,
    close_tab: MenuItem,
    disconnect: MenuItem,
    reconnect: MenuItem,
    copy_terminal: MenuItem,
    paste_terminal: MenuItem,
    select_terminal: MenuItem,
    terminal_search: MenuItem,
    toggle_sidebar: MenuItem,
    toggle_activity_rail: MenuItem,
    toggle_maximize: MenuItem,
    sftp_panel: CheckMenuItem,
    fragment_panel: CheckMenuItem,
    monitor_panel: CheckMenuItem,
    theme_submenu: Submenu,
    theme_stored_names: Vec<String>,
    theme_items: Vec<CheckMenuItem>,
    fragments: MenuItem,
    quick_fragments: MenuItem,
    send_sequences: MenuItem,
    rule_manager: MenuItem,
    command_history: MenuItem,
    paste_history: MenuItem,
    batch_exec: MenuItem,
    credentials: MenuItem,
    team_sign_in: MenuItem,
    team_members: MenuItem,
    cloud: MenuItem,
    session_logs: MenuItem,
    help_guide: MenuItem,
    help_online_docs: MenuItem,
    help_keys: MenuItem,
    ask_knowledge: MenuItem,
    audit_timeline: MenuItem,
    install_audit_agent: MenuItem,
    help_report_issue: MenuItem,
    diagnostics_menu: Submenu,
    open_crash_reports: MenuItem,
    open_hang_reports: MenuItem,
    help_about: MenuItem,
    last_lang: Option<UiLanguage>,
    /// #535：隐藏的片段快捷键槽（NSMenu keyEquivalent，终端聚焦时也能触发）。
    _fragment_shortcut_menu: Submenu,
    fragment_shortcut_slots: Vec<MenuItem>,
    fragment_shortcut_assignment: Vec<Option<String>>,
    fragment_shortcut_signature: Option<(bool, Vec<(String, FragmentShortcut)>)>,
    /// ⌘⌥T 加速键当前是否挂在「Local Shell」菜单项上（#519）。
    /// NSMenu 的 keyEquivalent 在窗口层就被 AppKit 匹配，按键根本到不了 egui，
    /// 所以弹窗/输入框持有键盘时必须把加速键摘掉，否则会绕过 `global_shortcuts_blocked`。
    local_shell_accel_armed: bool,
}

impl NativeAppMenu {
    pub fn install(
        theme_display_names: &[String],
        theme_stored_names: &[String],
        lang: UiLanguage,
    ) -> muda::Result<Self> {
        let l = menu::labels(lang);
        super::macos_app_name::set_application_display_name();

        let root = Menu::new();

        let app_menu = Submenu::new(APP_DISPLAY_NAME, true);
        let about = MenuItem::with_id("mistterm.app.about", l.about, true, None);
        let check_updates =
            MenuItem::with_id("mistterm.app.check_updates", l.check_updates, true, None);
        let preferences = MenuItem::with_id(
            "mistterm.app.preferences",
            l.preferences,
            true,
            Some(Accelerator::new(Some(Modifiers::SUPER), Code::Comma)),
        );
        let quit = MenuItem::with_id(
            "mistterm.app.quit",
            l.quit,
            true,
            Some(Accelerator::new(Some(Modifiers::SUPER), Code::KeyQ)),
        );
        app_menu.append(&about)?;
        app_menu.append(&check_updates)?;
        app_menu.append(&PredefinedMenuItem::separator())?;
        app_menu.append(&preferences)?;
        app_menu.append(&PredefinedMenuItem::separator())?;
        app_menu.append(&quit)?;

        // ── 终端 ──
        let terminal_menu = Submenu::new(l.terminal_menu, true);
        let new_session =
            MenuItem::with_id("mistterm.terminal.new_session", l.new_session, true, None);
        let new_tab = MenuItem::with_id("mistterm.terminal.new_tab", l.new_tab, true, None);
        let local_shell = MenuItem::with_id(
            "mistterm.terminal.local_shell",
            l.local_shell,
            true,
            Some(Accelerator::new(
                Some(Modifiers::SUPER | Modifiers::ALT),
                Code::KeyT,
            )),
        );
        let split_horizontal = MenuItem::with_id(
            "mistterm.terminal.split_horizontal",
            l.split_horizontal,
            true,
            Some(Accelerator::new(
                Some(Modifiers::SUPER | Modifiers::SHIFT),
                Code::KeyD,
            )),
        );
        let split_vertical = MenuItem::with_id(
            "mistterm.terminal.split_vertical",
            l.split_vertical,
            true,
            Some(Accelerator::new(
                Some(Modifiers::SUPER | Modifiers::SHIFT),
                Code::KeyU,
            )),
        );
        let broadcast_input = MenuItem::with_id(
            "mistterm.terminal.broadcast",
            l.broadcast_input,
            true,
            Some(Accelerator::new(
                Some(Modifiers::SUPER | Modifiers::SHIFT),
                Code::KeyB,
            )),
        );
        let merge_split =
            MenuItem::with_id("mistterm.terminal.merge_split", l.merge_split, true, None);
        let import_ssh =
            MenuItem::with_id("mistterm.terminal.import_ssh", l.import_ssh, true, None);
        let import_foreign = MenuItem::with_id(
            "mistterm.terminal.import_foreign",
            format!("{}…", l.import_foreign),
            true,
            None,
        );
        let close_tab = MenuItem::with_id("mistterm.terminal.close_tab", l.close_tab, true, None);
        let disconnect =
            MenuItem::with_id("mistterm.terminal.disconnect", l.disconnect, true, None);
        let reconnect = MenuItem::with_id("mistterm.terminal.reconnect", l.reconnect, true, None);
        let batch_exec =
            MenuItem::with_id("mistterm.terminal.batch_exec", l.batch_exec, true, None);
        terminal_menu.append(&new_session)?;
        terminal_menu.append(&new_tab)?;
        terminal_menu.append(&local_shell)?;
        terminal_menu.append(&PredefinedMenuItem::separator())?;
        terminal_menu.append(&split_horizontal)?;
        terminal_menu.append(&split_vertical)?;
        terminal_menu.append(&broadcast_input)?;
        terminal_menu.append(&merge_split)?;
        terminal_menu.append(&import_ssh)?;
        terminal_menu.append(&import_foreign)?;
        terminal_menu.append(&PredefinedMenuItem::separator())?;
        terminal_menu.append(&close_tab)?;
        terminal_menu.append(&PredefinedMenuItem::separator())?;
        terminal_menu.append(&disconnect)?;
        terminal_menu.append(&reconnect)?;
        terminal_menu.append(&PredefinedMenuItem::separator())?;
        terminal_menu.append(&batch_exec)?;

        // ── 编辑 ──
        // 勿使用 PredefinedMenuItem::copy/paste/select_all：与下方终端项重复，
        // 且 macOS 会在标准 Edit 项后注入 AutoFill / 听写 / 表情等系统菜单。
        let edit = Submenu::new(l.edit_menu, true);
        edit.append(&PredefinedMenuItem::undo(Some(l.undo)))?;
        edit.append(&PredefinedMenuItem::redo(Some(l.redo)))?;
        edit.append(&PredefinedMenuItem::separator())?;
        let copy_terminal = MenuItem::with_id("mistterm.edit.copy_terminal", l.copy, true, None);
        let paste_terminal = MenuItem::with_id("mistterm.edit.paste_terminal", l.paste, true, None);
        let select_terminal = MenuItem::with_id(
            "mistterm.edit.select_all_terminal",
            l.select_all,
            true,
            Some(Accelerator::new(
                Some(Modifiers::SUPER | Modifiers::SHIFT),
                Code::KeyA,
            )),
        );
        edit.append(&copy_terminal)?;
        edit.append(&paste_terminal)?;
        edit.append(&select_terminal)?;
        edit.append(&PredefinedMenuItem::separator())?;
        let terminal_search =
            MenuItem::with_id("mistterm.edit.find", l.find_in_terminal, true, None);
        edit.append(&terminal_search)?;

        // ── 视图：布局 / 面板 / 外观 ──
        let view = Submenu::new(l.view_menu, true);
        let toggle_sidebar = MenuItem::with_id(
            "mistterm.view.toggle_sidebar",
            l.collapse_sidebar,
            true,
            None,
        );
        let toggle_activity_rail = MenuItem::with_id(
            "mistterm.view.toggle_activity_rail",
            l.hide_activity_rail,
            true,
            Some(Accelerator::new(Some(Modifiers::SUPER), Code::KeyB)),
        );
        let toggle_maximize = MenuItem::with_id(
            "mistterm.view.toggle_maximize",
            l.maximize_window,
            true,
            None,
        );
        let sftp_panel =
            CheckMenuItem::with_id("mistterm.view.panel.sftp", l.sftp_panel, true, false, None);
        let fragment_panel = CheckMenuItem::with_id(
            "mistterm.view.panel.fragments",
            l.fragment_panel,
            true,
            false,
            None,
        );
        let monitor_panel = CheckMenuItem::with_id(
            "mistterm.view.panel.monitor",
            l.monitor_panel,
            true,
            false,
            None,
        );
        let (theme_submenu, theme_items) = build_theme_submenu(theme_display_names, l.theme_menu)?;
        view.append(&toggle_activity_rail)?;
        view.append(&toggle_sidebar)?;
        view.append(&toggle_maximize)?;
        view.append(&PredefinedMenuItem::separator())?;
        view.append(&sftp_panel)?;
        view.append(&fragment_panel)?;
        view.append(&monitor_panel)?;
        view.append(&PredefinedMenuItem::separator())?;
        view.append(&theme_submenu)?;

        // ── 团队 ──
        let team_menu = Submenu::new(l.team_menu, true);
        let team_sign_in = MenuItem::with_id("mistterm.team.sign_in", l.team_sign_in, true, None);
        let team_members = MenuItem::with_id("mistterm.team.members", l.team_members, true, None);
        let cloud = MenuItem::with_id("mistterm.team.cloud", l.cloud_sync, true, None);
        team_menu.append(&team_sign_in)?;
        team_menu.append(&team_members)?;
        team_menu.append(&PredefinedMenuItem::separator())?;
        team_menu.append(&cloud)?;

        // ── 工具（四段：片段与发送 / 历史 / 规则 / 账号与数据）──
        let tools = Submenu::new(l.tools_menu, true);
        let fragments =
            MenuItem::with_id("mistterm.tools.fragments", l.fragment_library, true, None);
        let quick_fragments = MenuItem::with_id(
            "mistterm.tools.quick_fragments",
            l.quick_fragments,
            true,
            None,
        );
        let send_sequences = MenuItem::with_id(
            "mistterm.tools.send_sequences",
            l.send_sequences,
            true,
            None,
        );
        let command_history = MenuItem::with_id(
            "mistterm.tools.command_history",
            l.command_history,
            true,
            None,
        );
        let paste_history = MenuItem::with_id(
            "mistterm.tools.paste_history",
            l.paste_history,
            true,
            Some(Accelerator::new(
                Some(Modifiers::SUPER | Modifiers::SHIFT),
                Code::KeyP,
            )),
        );
        let rule_manager =
            MenuItem::with_id("mistterm.tools.rule_manager", l.rule_manager, true, None);
        let credentials =
            MenuItem::with_id("mistterm.tools.credentials", l.credentials, true, None);
        let session_logs =
            MenuItem::with_id("mistterm.tools.session_logs", l.session_logs, true, None);
        // 1. 片段与发送
        tools.append(&fragments)?;
        tools.append(&quick_fragments)?;
        tools.append(&send_sequences)?;
        tools.append(&PredefinedMenuItem::separator())?;
        // 2. 历史
        tools.append(&command_history)?;
        tools.append(&paste_history)?;
        tools.append(&PredefinedMenuItem::separator())?;
        // 3. 规则与检查
        tools.append(&rule_manager)?;
        tools.append(&PredefinedMenuItem::separator())?;
        // 4. 账号与数据
        tools.append(&credentials)?;
        tools.append(&session_logs)?;
        // #535：片段快捷键必须挂在 NSMenu 上。AppKit 在窗口层匹配 keyEquivalent，
        // 按键到不了 egui 的 `poll_fragment_shortcut`。子菜单对用户隐藏，不新增可见文案。
        let fragment_shortcut_menu = Submenu::with_id(
            "mistterm.tools.fragment_shortcut_menu",
            FRAGMENT_SHORTCUT_HIDDEN_TITLE,
            true,
        );
        let mut fragment_shortcut_slots: Vec<MenuItem> =
            Vec::with_capacity(FRAGMENT_SHORTCUT_SLOT_COUNT);
        for i in 0..FRAGMENT_SHORTCUT_SLOT_COUNT {
            let item = MenuItem::with_id(
                format!("{FRAGMENT_SHORTCUT_SLOT_PREFIX}{i}"),
                FRAGMENT_SHORTCUT_HIDDEN_TITLE,
                true,
                None,
            );
            fragment_shortcut_menu.append(&item)?;
            fragment_shortcut_slots.push(item);
        }
        tools.append(&fragment_shortcut_menu)?;

        // ── 帮助 ──
        let help = Submenu::new(l.help_menu, true);
        let help_guide = MenuItem::with_id("mistterm.help.guide", l.help_guide, true, None);
        let help_online_docs =
            MenuItem::with_id("mistterm.help.online_docs", l.help_online_docs, true, None);
        let help_keys = MenuItem::with_id("mistterm.help.shortcuts", l.help_shortcuts, true, None);
        let ask_knowledge =
            MenuItem::with_id("mistterm.help.ask_knowledge", l.ask_knowledge, true, None);
        let audit_timeline =
            MenuItem::with_id("mistterm.help.audit_timeline", l.audit_timeline, true, None);
        let install_audit_agent = MenuItem::with_id(
            "mistterm.help.install_audit_agent",
            l.install_audit_agent,
            true,
            None,
        );
        let help_report_issue = MenuItem::with_id(
            "mistterm.help.report_issue",
            l.help_report_issue,
            true,
            None,
        );
        let diagnostics_menu = Submenu::new(l.diagnostics, true);
        let open_crash_reports = MenuItem::with_id(
            "mistterm.help.crash_reports",
            l.open_crash_reports,
            true,
            None,
        );
        let open_hang_reports = MenuItem::with_id(
            "mistterm.help.hang_reports",
            l.open_hang_reports,
            true,
            None,
        );
        let help_about = MenuItem::with_id("mistterm.help.about", l.help_about, true, None);
        help.append(&help_guide)?;
        help.append(&help_keys)?;
        help.append(&PredefinedMenuItem::separator())?;
        help.append(&help_online_docs)?;
        help.append(&ask_knowledge)?;
        help.append(&PredefinedMenuItem::separator())?;
        help.append(&audit_timeline)?;
        help.append(&install_audit_agent)?;
        help.append(&PredefinedMenuItem::separator())?;
        help.append(&help_report_issue)?;
        help.append(&PredefinedMenuItem::separator())?;
        diagnostics_menu.append(&open_crash_reports)?;
        diagnostics_menu.append(&open_hang_reports)?;
        help.append(&diagnostics_menu)?;
        help.append(&PredefinedMenuItem::separator())?;
        help.append(&help_about)?;

        root.append(&app_menu)?;
        root.append(&terminal_menu)?;
        root.append(&edit)?;
        root.append(&view)?;
        root.append(&team_menu)?;
        root.append(&tools)?;
        root.append(&help)?;

        root.init_for_nsapp();
        hide_nsmenu_items_with_title(FRAGMENT_SHORTCUT_HIDDEN_TITLE);
        super::macos_app_name::fix_menu_bar_application_title();
        let _ = help.set_as_help_menu_for_nsapp();

        Ok(Self {
            _root: root,
            _terminal_menu: terminal_menu,
            _edit_menu: edit,
            _view_menu: view,
            _team_menu: team_menu,
            _tools_menu: tools,
            _help_menu: help,
            about,
            check_updates,
            preferences,
            quit,
            new_session,
            new_tab,
            local_shell,
            split_horizontal,
            split_vertical,
            merge_split,
            broadcast_input,
            import_ssh,
            import_foreign,
            close_tab,
            disconnect,
            reconnect,
            copy_terminal,
            paste_terminal,
            select_terminal,
            terminal_search,
            toggle_sidebar,
            toggle_activity_rail,
            toggle_maximize,
            sftp_panel,
            fragment_panel,
            monitor_panel,
            theme_submenu,
            theme_stored_names: theme_stored_names.to_vec(),
            theme_items,
            fragments,
            quick_fragments,
            send_sequences,
            rule_manager,
            command_history,
            paste_history,
            batch_exec,
            credentials,
            team_sign_in,
            team_members,
            cloud,
            session_logs,
            help_guide,
            help_online_docs,
            help_keys,
            ask_knowledge,
            audit_timeline,
            install_audit_agent,
            help_report_issue,
            diagnostics_menu,
            open_crash_reports,
            open_hang_reports,
            help_about,
            last_lang: Some(lang),
            _fragment_shortcut_menu: fragment_shortcut_menu,
            fragment_shortcut_slots,
            fragment_shortcut_assignment: vec![None; FRAGMENT_SHORTCUT_SLOT_COUNT],
            fragment_shortcut_signature: None,
            local_shell_accel_armed: true,
        })
    }

    fn apply_locale(&self, lang: UiLanguage) {
        let l = menu::labels(lang);
        let _ = self.about.set_text(l.about);
        let _ = self.check_updates.set_text(l.check_updates);
        let _ = self.preferences.set_text(l.preferences);
        let _ = self.quit.set_text(l.quit);
        let _ = self._terminal_menu.set_text(l.terminal_menu);
        let _ = self.new_session.set_text(l.new_session);
        let _ = self.new_tab.set_text(l.new_tab);
        let _ = self.local_shell.set_text(l.local_shell);
        let _ = self.split_horizontal.set_text(l.split_horizontal);
        let _ = self.split_vertical.set_text(l.split_vertical);
        let _ = self.merge_split.set_text(l.merge_split);
        let _ = self.broadcast_input.set_text(l.broadcast_input);
        let _ = self.import_ssh.set_text(l.import_ssh);
        let _ = self
            .import_foreign
            .set_text(format!("{}…", l.import_foreign));
        let _ = self.close_tab.set_text(l.close_tab);
        let _ = self.disconnect.set_text(l.disconnect);
        let _ = self.reconnect.set_text(l.reconnect);
        let _ = self._edit_menu.set_text(l.edit_menu);
        let _ = self.copy_terminal.set_text(l.copy);
        let _ = self.paste_terminal.set_text(l.paste);
        let _ = self.select_terminal.set_text(l.select_all);
        let _ = self.terminal_search.set_text(l.find_in_terminal);
        let _ = self._view_menu.set_text(l.view_menu);
        let _ = self.sftp_panel.set_text(l.sftp_panel);
        let _ = self.fragment_panel.set_text(l.fragment_panel);
        let _ = self.monitor_panel.set_text(l.monitor_panel);
        let _ = self.theme_submenu.set_text(l.theme_menu);
        let _ = self._tools_menu.set_text(l.tools_menu);
        let _ = self.rule_manager.set_text(l.rule_manager);
        let _ = self.fragments.set_text(l.fragment_library);
        let _ = self.quick_fragments.set_text(l.quick_fragments);
        let _ = self.send_sequences.set_text(l.send_sequences);
        let _ = self.command_history.set_text(l.command_history);
        let _ = self.paste_history.set_text(l.paste_history);
        let _ = self.batch_exec.set_text(l.batch_exec);
        let _ = self.credentials.set_text(l.credentials);
        let _ = self.team_sign_in.set_text(l.team_sign_in);
        let _ = self.team_members.set_text(l.team_members);
        let _ = self.cloud.set_text(l.cloud_sync);
        let _ = self.session_logs.set_text(l.session_logs);
        let _ = self._help_menu.set_text(l.help_menu);
        let _ = self.help_guide.set_text(l.help_guide);
        let _ = self.help_online_docs.set_text(l.help_online_docs);
        let _ = self.help_keys.set_text(l.help_shortcuts);
        let _ = self.ask_knowledge.set_text(l.ask_knowledge);
        let _ = self.audit_timeline.set_text(l.audit_timeline);
        let _ = self.install_audit_agent.set_text(l.install_audit_agent);
        let _ = self.help_report_issue.set_text(l.help_report_issue);
        let _ = self.diagnostics_menu.set_text(l.diagnostics);
        let _ = self.open_crash_reports.set_text(l.open_crash_reports);
        let _ = self.open_hang_reports.set_text(l.open_hang_reports);
        let _ = self.help_about.set_text(l.help_about);
    }

    pub fn sync(
        &mut self,
        ctx: &eframe::egui::Context,
        lang: UiLanguage,
        ssh_import_enabled: bool,
        foreign_import_enabled: bool,
        sidebar_collapsed: bool,
        activity_rail_collapsed: bool,
        window_maximized: bool,
        show_sftp_panel: bool,
        show_fragment_panel: bool,
        show_monitor_panel: bool,
        theme_index: usize,
        // ⌘⌥T 是否该由菜单加速键接管（#519）。为 false 时把加速键摘掉，
        // 让按键回到窗口/egui，由 `global_shortcuts_blocked` 决定是否放行。
        local_shell_shortcut_armed: bool,
    ) {
        if self.last_lang != Some(lang) {
            self.apply_locale(lang);
            self.last_lang = Some(lang);
        }
        for (i, stored) in self.theme_stored_names.iter().enumerate() {
            if let Some(item) = self.theme_items.get(i) {
                let label = crate::i18n::theme_display_name(ctx, stored);
                let _ = item.set_text(label.as_ref());
            }
        }
        let l = menu::labels(lang);
        let _ = self.import_ssh.set_enabled(ssh_import_enabled);
        // foreign 只依赖 session-import 模块开关，与 ssh_config 文件是否存在解耦（#139 review 问题 2）。
        let _ = self.import_foreign.set_enabled(foreign_import_enabled);
        let _ = self.sftp_panel.set_checked(show_sftp_panel);
        let _ = self.fragment_panel.set_checked(show_fragment_panel);
        let _ = self.monitor_panel.set_checked(show_monitor_panel);
        for (i, item) in self.theme_items.iter().enumerate() {
            let _ = item.set_checked(i == theme_index);
        }
        let sidebar_label = if sidebar_collapsed {
            l.expand_sidebar
        } else {
            l.collapse_sidebar
        };
        let _ = self.toggle_sidebar.set_text(sidebar_label);
        let rail_label = if activity_rail_collapsed {
            l.show_activity_rail
        } else {
            l.hide_activity_rail
        };
        let _ = self.toggle_activity_rail.set_text(rail_label);
        let maximize_label = if window_maximized {
            l.restore_window
        } else {
            l.maximize_window
        };
        let _ = self.toggle_maximize.set_text(maximize_label);
        // #519：只有 egui 侧本该处理 ⌘⌥T 时才把加速键挂在菜单项上。
        // 弹窗/输入框吃键时摘掉，按键就回到窗口，被 `global_shortcuts_blocked` 挡住，
        // 不会出现「表单里按 ⌘⌥T 又开一个本机终端」。菜单项本身保持可点。
        //
        // muda 0.19 的 `set_accelerator(None)` 只更新内部字段，不会调用
        // `NSMenuItem.setKeyEquivalent("")`，系统菜单仍会匹配 ⌘⌥T。
        // 摘掉时必须再清一次真正的 NSMenuItem。
        if local_shell_shortcut_armed {
            if !self.local_shell_accel_armed {
                let accel = Some(Accelerator::new(
                    Some(Modifiers::SUPER | Modifiers::ALT),
                    Code::KeyT,
                ));
                if self.local_shell.set_accelerator(accel).is_ok() {
                    self.local_shell_accel_armed = true;
                }
            }
        } else {
            let _ = self.local_shell.set_accelerator(None);
            clear_nsmenu_item_key_equivalent(menu::labels(lang).local_shell);
            self.local_shell_accel_armed = false;
        }
    }

    /// #535：把已保存的片段快捷键挂到隐藏菜单槽上（或在库打开时摘掉）。
    ///
    /// AppKit 在窗口层匹配 keyEquivalent，按键到不了 `poll_fragment_shortcut`。
    /// 与 ⌘C/⌘V、#519 的 ⌘⌥T 同一条菜单路径。命令片段库打开时必须摘掉，
    /// 否则录制也收不到 Event::Key。
    pub fn sync_fragment_shortcuts(&mut self, armed: bool, store: &FragmentShortcutStore) {
        let mut snapshot: Vec<(String, FragmentShortcut)> = store
            .bindings
            .iter()
            .map(|(id, sc)| (id.clone(), sc.clone()))
            .collect();
        snapshot.sort_by(|a, b| a.0.cmp(&b.0));
        let sig = (armed, snapshot.clone());
        if self.fragment_shortcut_signature.as_ref() == Some(&sig) {
            return;
        }

        for slot in &self.fragment_shortcut_slots {
            let _ = slot.set_accelerator(None);
        }
        // muda 0.19 的 set_accelerator(None) 不会清 NSMenuItem.keyEquivalent。
        clear_all_key_equivalents_with_title(FRAGMENT_SHORTCUT_HIDDEN_TITLE);
        self.fragment_shortcut_assignment.fill(None);

        if armed {
            let mut slot = 0usize;
            for (id, sc) in &snapshot {
                if slot >= self.fragment_shortcut_slots.len() {
                    break;
                }
                let Some(spec) = macos_key_equivalent_spec(sc) else {
                    continue;
                };
                let Some(accel) = accelerator_from_spec(&spec) else {
                    continue;
                };
                if self.fragment_shortcut_slots[slot]
                    .set_accelerator(Some(accel))
                    .is_ok()
                {
                    self.fragment_shortcut_assignment[slot] = Some(id.clone());
                    slot += 1;
                }
            }
        }
        hide_nsmenu_items_with_title(FRAGMENT_SHORTCUT_HIDDEN_TITLE);
        self.fragment_shortcut_signature = Some(sig);
    }

    pub fn drain_events(&self) -> NativeMenuEvents {
        let mut actions = Vec::new();
        let mut fragment_ids = Vec::new();
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            let id = event.id.as_ref();
            if let Some(rest) = id.strip_prefix(FRAGMENT_SHORTCUT_SLOT_PREFIX) {
                if let Ok(idx) = rest.parse::<usize>() {
                    if let Some(Some(fid)) = self.fragment_shortcut_assignment.get(idx) {
                        fragment_ids.push(fid.clone());
                    }
                }
                continue;
            }
            if let Some(action) = action_for_id(id) {
                actions.push(action);
            }
        }
        NativeMenuEvents {
            actions,
            fragment_ids,
        }
    }
}

/// 一次菜单事件抽取：内置菜单动作 + 命中的片段 id。
pub struct NativeMenuEvents {
    pub actions: Vec<MacMenuAction>,
    pub fragment_ids: Vec<String>,
}

fn accelerator_from_spec(
    spec: &crate::core::fragment_shortcuts::MacosKeyEquivalentSpec,
) -> Option<Accelerator> {
    let mut parts: Vec<&str> = Vec::new();
    if spec.command {
        parts.push("super");
    }
    if spec.ctrl {
        parts.push("control");
    }
    if spec.alt {
        parts.push("alt");
    }
    if spec.shift {
        parts.push("shift");
    }
    parts.push(spec.code_name);
    Accelerator::try_from(parts.join("+")).ok()
}

fn hide_nsmenu_items_with_title(item_title: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(main_menu) = app.mainMenu() else {
        return;
    };
    hide_matching_items(&main_menu, item_title);
}

fn hide_matching_items(menu: &NSMenu, item_title: &str) {
    for i in 0..menu.numberOfItems() {
        let Some(item) = menu.itemAtIndex(i) else {
            continue;
        };
        if item.title().to_string() == item_title {
            item.setHidden(true);
        }
        if let Some(submenu) = item.submenu() {
            hide_matching_items(&submenu, item_title);
        }
    }
}

fn clear_all_key_equivalents_with_title(item_title: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(main_menu) = app.mainMenu() else {
        return;
    };
    clear_all_matching_key_equivalents(&main_menu, item_title);
}

fn clear_all_matching_key_equivalents(menu: &NSMenu, item_title: &str) {
    let empty = NSString::from_str("");
    for i in 0..menu.numberOfItems() {
        let Some(item) = menu.itemAtIndex(i) else {
            continue;
        };
        if item.title().to_string() == item_title {
            item.setKeyEquivalent(&empty);
            item.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
        }
        if let Some(submenu) = item.submenu() {
            clear_all_matching_key_equivalents(&submenu, item_title);
        }
    }
}

/// 清掉「本机终端」菜单项上的 ⌘⌥T。
///
/// muda 0.19 在 `set_accelerator(None)` 时不会改 NSMenuItem 的 keyEquivalent，
/// AppKit 仍会在窗口层把按键当成菜单加速键吃掉。
fn clear_nsmenu_item_key_equivalent(item_title: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(main_menu) = app.mainMenu() else {
        return;
    };
    let _ = clear_matching_key_equivalent(&main_menu, item_title);
}

fn clear_matching_key_equivalent(menu: &NSMenu, item_title: &str) -> bool {
    let cmd_option = NSEventModifierFlags::Command | NSEventModifierFlags::Option;
    let empty = NSString::from_str("");
    for i in 0..menu.numberOfItems() {
        let Some(item) = menu.itemAtIndex(i) else {
            continue;
        };
        if nsmenu_item_needs_accel_cleared(&item, item_title, cmd_option) {
            item.setKeyEquivalent(&empty);
            item.setKeyEquivalentModifierMask(NSEventModifierFlags::empty());
            return true;
        }
        if let Some(submenu) = item.submenu() {
            if clear_matching_key_equivalent(&submenu, item_title) {
                return true;
            }
        }
    }
    false
}

fn nsmenu_item_needs_accel_cleared(
    item: &NSMenuItem,
    item_title: &str,
    cmd_option: NSEventModifierFlags,
) -> bool {
    if item.title().to_string() == item_title {
        return true;
    }
    item.keyEquivalent().to_string().eq_ignore_ascii_case("t")
        && item.keyEquivalentModifierMask().contains(cmd_option)
}

fn build_theme_submenu(
    theme_names: &[String],
    title: &str,
) -> muda::Result<(Submenu, Vec<CheckMenuItem>)> {
    let submenu = Submenu::new(title, true);
    let mut items = Vec::with_capacity(theme_names.len());
    for (i, name) in theme_names.iter().enumerate() {
        let id = format!("mistterm.view.theme.{i}");
        let item = CheckMenuItem::with_id(id, name.as_str(), true, false, None);
        submenu.append(&item)?;
        items.push(item);
    }
    Ok((submenu, items))
}

fn action_for_id(id: &str) -> Option<MacMenuAction> {
    match id {
        "mistterm.app.about" | "mistterm.help.about" => Some(MacMenuAction::About),
        "mistterm.app.check_updates" => Some(MacMenuAction::CheckForUpdates),
        "mistterm.app.preferences" => Some(MacMenuAction::Preferences),
        "mistterm.app.quit" => Some(MacMenuAction::Quit),
        "mistterm.terminal.import_ssh" | "mistterm.file.import_ssh" => {
            Some(MacMenuAction::ImportSsh)
        }
        "mistterm.terminal.import_foreign" => Some(MacMenuAction::ImportForeign),
        "mistterm.terminal.new_session" | "mistterm.file.new_session" => {
            Some(MacMenuAction::NewSession)
        }
        "mistterm.terminal.new_tab" => Some(MacMenuAction::NewTab),
        "mistterm.terminal.local_shell" => Some(MacMenuAction::LocalShell),
        "mistterm.terminal.split_horizontal" => Some(MacMenuAction::SplitHorizontal),
        "mistterm.terminal.split_vertical" => Some(MacMenuAction::SplitVertical),
        "mistterm.terminal.merge_split" => Some(MacMenuAction::MergeSplit),
        "mistterm.terminal.broadcast" => Some(MacMenuAction::ToggleBroadcast),
        "mistterm.terminal.close_tab" | "mistterm.file.close_tab" => Some(MacMenuAction::CloseTab),
        "mistterm.terminal.disconnect" | "mistterm.file.disconnect" => {
            Some(MacMenuAction::DisconnectSsh)
        }
        "mistterm.terminal.reconnect" | "mistterm.file.reconnect" => {
            Some(MacMenuAction::ReconnectTab)
        }
        "mistterm.edit.copy_terminal" => Some(MacMenuAction::CopyTerminal),
        "mistterm.edit.paste_terminal" => Some(MacMenuAction::PasteToTerminal),
        "mistterm.edit.select_all_terminal" => Some(MacMenuAction::SelectAllTerminal),
        "mistterm.edit.find" => Some(MacMenuAction::TerminalSearch),
        "mistterm.view.toggle_sidebar" => Some(MacMenuAction::ToggleSidebar),
        "mistterm.view.toggle_activity_rail" => Some(MacMenuAction::ToggleActivityRail),
        "mistterm.view.toggle_maximize" => Some(MacMenuAction::ToggleMaximize),
        "mistterm.view.panel.sftp" | "mistterm.view.sftp" => Some(MacMenuAction::ToggleSftp),
        "mistterm.view.panel.fragments" => Some(MacMenuAction::ToggleFragmentSidebar),
        "mistterm.view.panel.monitor" => Some(MacMenuAction::ToggleMonitorPanel),
        "mistterm.tools.rule_manager" => Some(MacMenuAction::RuleManager),
        "mistterm.tools.fragments" => Some(MacMenuAction::FragmentLibrary),
        "mistterm.tools.quick_fragments" => Some(MacMenuAction::QuickFragmentSelector),
        "mistterm.tools.send_sequences" => Some(MacMenuAction::SendSequences),
        "mistterm.tools.command_history" => Some(MacMenuAction::CommandHistory),
        "mistterm.tools.paste_history" => Some(MacMenuAction::PasteHistory),
        "mistterm.terminal.batch_exec" | "mistterm.tools.batch_exec" => {
            Some(MacMenuAction::BatchExec)
        }
        "mistterm.tools.credentials" => Some(MacMenuAction::CredentialPanel),
        "mistterm.team.sign_in" | "mistterm.tools.team_account" => Some(MacMenuAction::TeamAccount),
        "mistterm.team.members" => Some(MacMenuAction::TeamMembers),
        "mistterm.team.cloud" | "mistterm.tools.cloud" => Some(MacMenuAction::CloudSync),
        "mistterm.tools.session_logs" => Some(MacMenuAction::SessionLogBrowser),
        "mistterm.help.guide" => Some(MacMenuAction::HelpUserGuide),
        "mistterm.help.online_docs" => Some(MacMenuAction::HelpOnlineDocs),
        "mistterm.help.shortcuts" => Some(MacMenuAction::HelpShortcuts),
        "mistterm.help.ask_knowledge" => Some(MacMenuAction::AskKnowledge),
        "mistterm.help.audit_timeline" => Some(MacMenuAction::AuditTimeline),
        "mistterm.help.install_audit_agent" => Some(MacMenuAction::InstallAuditAgent),
        "mistterm.help.report_issue" => Some(MacMenuAction::HelpReportIssue),
        "mistterm.help.crash_reports" => Some(MacMenuAction::OpenCrashReports),
        "mistterm.help.hang_reports" => Some(MacMenuAction::OpenHangReports),
        _ if id.starts_with("mistterm.view.theme.") => id
            .strip_prefix("mistterm.view.theme.")
            .and_then(|n| n.parse().ok())
            .map(MacMenuAction::Theme),
        _ => None,
    }
}
