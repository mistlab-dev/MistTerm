//! 主应用程序
//!
//! 包含主窗口、侧边栏、终端区域等。
//!
//! 传文件三种入口彼此独立：**终端内 `rz`+ZMODEM**、**SFTP 侧栏**、**工具栏「上传」SCP 直传**。

use crate::core::batch_exec::{
    run_batch_parallel, BatchExecJob, BatchExecRow, BatchTarget, TEAM_TARGET_PREFIX,
};
use crate::core::{
    append_dynamic_forward_line, append_local_forward_line, append_remote_forward_line,
    remove_dynamic_forward_line, remove_local_forward_line, remove_remote_forward_line,
    apply_vault_for_team, candidate_to_session, command_preview, default_ssh_config_path,
    expand_command_template, expand_fragment_command_stages, expand_rhai_blocks, gate_decision,
    is_already_imported, list_placeholder_keys, merge_rhai_context, parse_dynamic_forwards_text,
    parse_local_forwards_text, parse_remote_forwards_text, parse_ssh_config_file,
    parse_vault_credential_path, pending_imports, spawn_cleanup_old_logs,
    AppSettings, AuditCategory, AuditEvent, AuditLogger, AuditOutcome, AiContext, CmdAuditAction,
    CmdAuditAlertRequest, CmdAuditCacheStore, CmdAuditEngine, CmdAuditResult, CmdAuditSource,
    AuditTimeline, TimelineEntry, TimelineOutcome,
    CommandHistory, CommandSendResult, Credential, CredentialAuthKind, FragmentManager,
    FragmentStats, HangReporter, HangSnapshot, PortForwardKind,
    SecretBackend, SecretResolver,
    ServerAuditEvent, SessionConfig, SessionLogSettings, SessionLogWriter, SessionManager,
    SessionSortBy, SortBy, SshConfigCandidate, SshConfigParseResult, SshInfo, TeamService, TempKeyFile,
    suggest_compliant_after_block_with_env, DEFAULT_RETENTION_DAYS,
    candidate_from_failed_command, candidate_from_success_recommendation,
    retrieve_team_knowledge, clean_ask_intent, DocSearchHit, KnowledgeHit,
    RunbookSearchContext,
    FragmentCandidate, SuggestionEnvContext,
};
use crate::ssh::{JumpHop, SshConfig};
use crate::ui::ai_panel::AiPanel;
use crate::ui::batch_exec_dialog::{BatchExecDialog, BatchExecUiAction};
use crate::ui::cloud_sync_panel::{CloudSyncDeps, CloudSyncPanel};
use crate::ui::command_history_overlay::{CommandHistoryAction, CommandHistoryOverlay};
use crate::ui::paste_history_overlay::PasteHistoryAction;
use crate::ui::credential_panel::{CredentialPanel, CredentialPanelAction};
use crate::ui::help_docs_dialog::{HelpDocsDialog, HelpPage};
use crate::ui::layout_util;
use crate::ui::monitor_panel::MonitorPanel;
use crate::ui::port_forward_panel::PortForwardPanel;
use crate::ui::session_log_dialog::SessionLogDialog;
use crate::ui::sftp_panel::SftpPanel;
use crate::ui::sidebar::Sidebar;
use crate::ui::ssh_config_import_dialog::SshConfigImportDialog;
use crate::ui::foreign_import_dialog::ForeignImportDialog;
use crate::ui::tab_pane::{TabLayout, TerminalPane, TerminalTab};
use crate::ui::team_fragment_dialog::{
    open_create_editor, open_edit_editor, show_team_fragment_conflict_modal,
    show_team_fragment_editor_modal,
};
use crate::ui::team_fragment_extras_dialog::{
    open_shares, open_team_settings, open_versions, show_fragment_shares_modal,
    show_fragment_versions_modal, show_team_settings_modal, TeamSettingsState,
};
use crate::ui::team_members_dialog::TeamMembersDialog;
use crate::ui::team_ui::TeamLoginForm;
use crate::ui::terminal::TerminalView;
use crate::ui::theme::ThemeManager;
use crate::ui::vault_form::VaultSecretForm;
use eframe::egui;
use crate::ui::file_dialog::FileDialog;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::time::{Duration, Instant};

#[path = "app_notifications.rs"]
mod notifications;
pub(crate) use notifications::{ActiveToast, ToastAction, ToastKind};
use notifications::status_message_body;

#[path = "app_responsive.rs"]
mod responsive;
use responsive::ResponsiveLayoutBand;

#[path = "app_shortcuts.rs"]
mod shortcuts;
pub(crate) use shortcuts::mistterm_functional_spec_shortcuts;

/// eframe 自定义持久化键(RON)；与 egui 自带的窗口几何持久化并存(FUNCTIONAL_SPEC §8.1)
const MISTTERM_UI_STORAGE_KEY: &str = "mistterm_ui_v1";

/// 命令片段侧栏：个人库 vs 团队同步库。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum FragmentListScope {
    #[default]
    Personal,
    Team,
    Market,
}

/// 侧栏片段列表整行点击后的动作。
///
/// `fragment_list_row` 已改为整行 `Sense::click()`，子 Label 不抢事件，
/// 因此插入/选中必须以 `row.clicked()` 为准，而不是标题 Label。
/// 个人库与市场是点击即插入；团队范围点行只选中，编辑/删除走工具栏。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FragmentListRowClickAction {
    Insert,
    SelectTeam,
}

pub(crate) fn fragment_list_row_click_action(
    scope: FragmentListScope,
    row_clicked: bool,
) -> Option<FragmentListRowClickAction> {
    if !row_clicked {
        return None;
    }
    match scope {
        FragmentListScope::Team => Some(FragmentListRowClickAction::SelectTeam),
        FragmentListScope::Personal | FragmentListScope::Market => {
            Some(FragmentListRowClickAction::Insert)
        }
    }
}

#[cfg(test)]
mod fragment_list_row_click_tests {
    use super::{
        fragment_list_row_click_action, FragmentListRowClickAction, FragmentListScope,
    };

    #[test]
    fn personal_row_click_inserts() {
        assert_eq!(
            fragment_list_row_click_action(FragmentListScope::Personal, true),
            Some(FragmentListRowClickAction::Insert)
        );
    }

    #[test]
    fn market_row_click_inserts() {
        assert_eq!(
            fragment_list_row_click_action(FragmentListScope::Market, true),
            Some(FragmentListRowClickAction::Insert)
        );
    }

    #[test]
    fn team_row_click_selects_only() {
        assert_eq!(
            fragment_list_row_click_action(FragmentListScope::Team, true),
            Some(FragmentListRowClickAction::SelectTeam)
        );
    }

    #[test]
    fn no_click_is_a_no_op_in_every_scope() {
        for scope in [
            FragmentListScope::Personal,
            FragmentListScope::Team,
            FragmentListScope::Market,
        ] {
            assert_eq!(fragment_list_row_click_action(scope, false), None);
        }
    }
}

#[cfg(test)]
mod fragment_placeholder_tests {
    use super::placeholders_needing_user;

    #[test]
    fn name_placeholder_needs_the_fill_variables_dialog() {
        // #510 验收：`echo hello-<name>` 必须弹出填写窗，不得把 name 当成会话名自动替换。
        let keys = placeholders_needing_user("echo hello-<name>");
        assert_eq!(keys, vec!["name".to_string()]);
    }

    #[test]
    fn session_and_session_name_still_auto_fill() {
        assert!(placeholders_needing_user("echo <session>").is_empty());
        assert!(placeholders_needing_user("echo <session_name>").is_empty());
    }

    #[test]
    fn real_session_fields_still_auto_fill() {
        assert!(placeholders_needing_user("ssh <user>@<host> -p <port>").is_empty());
        assert!(placeholders_needing_user("ssh <username>@<hostname>").is_empty());
    }

    #[test]
    fn custom_placeholders_still_need_user() {
        let keys = placeholders_needing_user("ping <svc> as <name>");
        assert_eq!(keys, vec!["svc".to_string(), "name".to_string()]);
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct MistTermUiPersist {
    sidebar_width: f32,
    sidebar_collapsed: bool,
    sidebar_user_dismissed_responsive: bool,
    #[serde(default)]
    auto_reconnect_enabled: bool,
    #[serde(default)]
    terminal_font_preset: crate::platform::TerminalFontPreset,
    /// 本机等宽家族名。空则用 [`terminal_font_preset`]。
    #[serde(default)]
    terminal_font_family: String,
    #[serde(default = "default_terminal_font_size_persist")]
    terminal_font_size: f32,
    #[serde(default)]
    session_sort_by: SessionSortBy,
    #[serde(default = "default_session_log_enabled")]
    session_log_enabled: bool,
    #[serde(default = "default_keepalive_enabled_persist")]
    default_keepalive_enabled: bool,
    #[serde(default = "default_keepalive_interval_persist")]
    default_keepalive_interval_secs: u32,
    #[serde(default = "default_keepalive_count_max_persist")]
    default_keepalive_count_max: u8,
    #[serde(default)]
    session_log_retention_days: u32,
    #[serde(default)]
    session_log_include_ansi: bool,
    #[serde(default)]
    ssh_import_banner_dismissed: bool,
    /// 沉浸式模式(默认关)：藏活动栏与顶栏菜单，标签进顶栏。持久化字段名沿用旧键。
    #[serde(default)]
    activity_rail_collapsed: bool,
    /// 连接列表改为默认展开后，只迁移一次，之后尊重用户自己收起。
    #[serde(default)]
    connection_list_opened_once: bool,
}

fn default_session_log_enabled() -> bool {
    true
}
fn default_keepalive_enabled_persist() -> bool {
    true
}
fn default_keepalive_interval_persist() -> u32 {
    30
}
fn default_keepalive_count_max_persist() -> u8 {
    3
}
fn default_terminal_font_size_persist() -> f32 {
    crate::platform::DEFAULT_TERMINAL_FONT_SIZE
}


fn history_fragment_category_label(_ctx: &egui::Context) -> String {
    // Canonical store language matches starters (ZH); UI localizes via fragment_display_category.
    "来自历史记录".to_string()
}

fn history_command_snippet_title(ctx: &egui::Context, command: &str) -> String {
    let preview: String = command
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(40)
        .collect();
    let preview = if preview.is_empty() { "…".to_string() } else { preview };
    match crate::i18n::language(ctx) {
        crate::i18n::UiLanguage::Zh => format!("历史命令：{preview}"),
        crate::i18n::UiLanguage::En => format!("History: {preview}"),
    }
}

/// 设计文档 §5.4：`{次数}次 · {成功率}%成功 · {耗时}s`
fn format_fragment_stats_line(ctx: &egui::Context, frag: &FragmentStats) -> String {
    if frag.usage_count == 0 {
        // Built-in starters should not look unused / unfinished.
        if crate::core::is_starter_fragment(frag) {
            return String::new();
        }
        return crate::i18n::tr(ctx, "Not used yet", "尚未使用").to_string();
    }
    let rate = (frag.success_count as f32 / frag.usage_count as f32) * 100.0;
    let avg_s = frag.total_time_ms as f64 / frag.usage_count as f64 / 1000.0;
    format!(
        "{}{} · {:.0}%{} · {:.1}s",
        frag.usage_count,
        crate::i18n::tr(ctx, "×", "次"),
        rate,
        crate::i18n::tr(ctx, " success", "成功"),
        avg_s,
    )
}

fn localize_terminal_insert_fragment_error(ctx: &egui::Context, err: &str) -> String {
    match err {
        TerminalView::ERR_FRAGMENT_NOT_CONNECTED => {
            crate::i18n::tr(ctx, "Terminal not connected", "终端未连接").to_string()
        }
        TerminalView::ERR_FRAGMENT_NO_SSH_HANDLE => {
            crate::i18n::tr(ctx, "SSH session handle unavailable", "连接句柄不可用").to_string()
        }
        s if let Some(rest) = s.strip_prefix(TerminalView::FRAGMENT_SEND_FAILED_PREFIX) => {
            format!(
                "{}: {}",
                crate::i18n::tr(ctx, "Send failed", "发送失败"),
                rest
            )
        }
        _ => err.to_string(),
    }
}

/// 流水线：先 `{{ … }}`(Rhai)再 `expand_command_template` 替换会话字段，避免 `{{ md5(<user>) }}` 被提前展开成非法 Rhai；仍含 `<key>` 时需用户填写。
const SESSION_PLACEHOLDER_KEYS: &[&str] = &[
    "host",
    "hostname",
    "user",
    "username",
    "port",
    "session",
    "session_name",
];

pub(crate) fn placeholders_needing_user(template: &str) -> Vec<String> {
    list_placeholder_keys(template)
        .into_iter()
        .filter(|k| !SESSION_PLACEHOLDER_KEYS.contains(&k.as_str()))
        .collect()
}

/// 变量输入对话框状态
#[derive(Clone, Debug, Default)]
pub struct FragmentVariableDialog {
    pub open: bool,
    pub fragment_id: Option<String>,
    pub fragment_title: String,
    pub values: std::collections::HashMap<String, String>,
    /// 为 true 时在终端内插入(粘贴)；为 false 时直接「执行」发送一行命令。
    pub paste_after_fill: bool,
    /// 发送前可编辑的最终命令(含 `{{ … }}` 时在确认时会再次求值)。
    pub command_edit: String,
    /// 点「插入/执行」时若 `{{ … }}` 展开失败，在弹窗内展示(避免用户以为按钮失灵)。
    pub last_finalize_error: Option<String>,
    /// #488：弹窗刚打开时为 true，首个输入框本帧 `request_focus` 后即清零，
    /// 让用户打开弹窗就能直接输入，无需先点输入框。
    pub focus_first_input: bool,
}

/// 「填写片段变量」弹窗关闭后的动作(插入终端 vs ⌘J 直接发送)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FragmentVarsCompletion {
    /// 右侧栏逻辑：粘贴进终端并记 usage 统计
    #[default]
    PasteInsertStats,
    /// 快速选择器：合成一行后发出去
    QuickExecuteSend,
}

/// 快速片段选择器状态
#[derive(Clone, Debug, Default)]
pub struct FragmentQuickSelector {
    pub open: bool,
    pub search_query: String,
    pub selected_index: usize,
}

/// 右侧辅助 dock 种类(可同时打开多个；Foreground 命中区与绘制顺序保证各栏 × 可点)。
#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveRightDock {
    Fragment,
    Credential,
    CloudSync,
    Sftp,
    Monitor,
    PortForward,
    Ai,
    /// 排障复盘草稿预览（#67）：右抽屉内嵌编辑，非独立弹窗。
    Postmortem,
}

/// 开新标签/分屏时：源 pane 带外 cwd 刷新尚未完成，先用缓存建窗，结果到了再补路径。
///
/// 用 `session_id` + `pane_token` 作稳定身份，不用 tab/pane 下标——约 1.2s 窗口内
/// 关左侧标签会导致下标漂移，分屏尤其可能把 `cd` 注入错误会话。
struct PendingInheritCwd {
    source_session_id: String,
    source_pane_token: u64,
    dest_session_id: String,
    dest_pane_token: u64,
    /// 登记时同会话 → 迟到投递只更新路径；跨会话带 `origin`（未知则根本不登记）。
    same_session: bool,
    origin: Option<crate::terminal::shell_integration::RemoteIdentity>,
    started: Instant,
}

/// 无输入且无焦点/遮挡边沿时的兜底重绘。主路径靠 viewport focused/occluded 边沿
/// `request_repaint`；本间隔只防平台不报那些事件。**不是**帧率目标。
const IDLE_SELF_HEAL_REPAINT: Duration = Duration::from_secs(5);

/// 主应用程序
pub struct MistTermApp {
    /// 全局应用动作总线
    action_bus: crate::ui::action::ActionBus,
    /// 会话管理器
    session_manager: SessionManager,
    /// Fragment/命令面板/市场/发送序列/粘贴历史 域状态（P1b 收编，含原 fragment_manager/shortcut_store 等 44 字段）
    pub(crate) fragment_state: crate::ui::fragment_state::FragmentState,
    /// 命名发送序列。和片段库分开存，重放只打当前窗格。
    send_replay: Option<SequenceReplay>,
    /// 本帧键盘复制的选区文字，帧末核对后再提示「已复制」。
    pending_terminal_copy: Option<String>,

    /// 当前选中的会话 ID
    selected_session_id: Option<String>,

    /// 侧边栏状态
    sidebar_collapsed: bool,
    /// 沉浸式：藏活动栏与顶栏菜单，标签进顶栏；默认 false。
    activity_rail_collapsed: bool,
    /// 最近一次应用到窗口的 decorations 状态(避免每帧 set_decorations)。
    window_decorated_applied: Option<bool>,
    sidebar_width: f32,
    /// 用户曾主动折叠左侧连接栏；宽屏时响应式不自动展开(FUNCTIONAL_SPEC §8 注意)
    sidebar_user_dismissed_responsive: bool,
    /// 已做过「连接列表默认展开」的一次性迁移。
    connection_list_opened_once: bool,
    /// 上一帧的响应式布局档位(窄 / 中 / 宽)，仅用于检测变化
    last_responsive_layout_band: Option<ResponsiveLayoutBand>,

    /// 终端标签页
    tabs: Vec<TerminalTab>,
    active_tab: Option<usize>,
    /// #454：标签栏水平滚动偏移（内容坐标，像素）。
    tab_strip_scroll_x: f32,
    /// 最近一次已滚入可视区的活动标签；与 `active_tab` 不同则下一帧滚入。
    tab_strip_synced_active: Option<usize>,

    /// 状态栏信息
    status_message: String,
    /// 扩展模块注册表（#117）：Host 统筹持有并共享给各 TerminalView。
    module_registry: std::sync::Arc<crate::capability::ModuleRegistry>,
    /// 输出触发规则。与 registry 里的模块共享，保存后下一行输出即生效。
    output_trigger_rules: crate::modules::output_trigger::OutputTriggerStore,
    display_link_rules: crate::modules::display_link::DisplayLinkStore,
    cmd_audit_personal_rules: crate::core::cmd_audit_personal::CmdAuditPersonalStore,
    /// #201：上一帧窗口焦点（viewport focused 边沿检测）。
    prev_viewport_focused: bool,
    /// 上一帧是否遮挡；false→true 边沿不做事，true→false / 获焦边沿立刻重绘。
    prev_viewport_occluded: bool,
    /// #201：标签切换记录的前台重连待检项（下一帧统一处理）。
    pending_foreground_reconnect: Option<usize>,
    /// #392：新开标签待继承的目录（open_new_tab 时记下，push_tab_connecting 消费）。
    pending_new_tab_cwd: Option<String>,
    /// 继承 cwd：源会话带外刷新异步进行中，结果回来再投递到目标 pane（勿在 UI 线程 sleep）。
    pending_inherit_cwd: Vec<PendingInheritCwd>,
    rule_manager_dialog: crate::ui::rule_manager_dialog::RuleManagerDialog,

    /// 是否显示新建会话对话框



    /// 关于 → 开源许可(第三方许可证全文)

    /// #189：启动检测到上次运行有未提示过的崩溃时弹一次的提示窗。
    crash_notice: Option<crate::core::crash_reporter::CrashNotice>,
    /// 自动更新：后台检查状态与「软件更新」窗口。
    update_ui: update::UpdateUi,
    /// 原型 / 常见桌面习惯：⌘, 偏好设置(主题等)

    /// 偏好设置 → Vault Token 输入草稿(不落盘；保存时写入钥匙串)
    pref_vault_token_draft: String,
    /// 偏好「默认本地目录」输入框草稿（失焦/回车时校验并保存）。
    pref_local_dir_draft: Option<String>,
    /// 本帧命令片段 `SidePanel` 槽位矩形(`ui.max_rect()`)
    /// 本帧任意右侧 dock(片段/SFTP/监控等)与主区交界的最左 **屏幕 x**(多栏时取 min，即贴主区的那条边)
    right_dock_outer_left_x: Option<f32>,
    /// 弹窗开关集合（P1c 收编：new/edit/about/licenses/preferences/ai_settings/audit_timeline/agent_install/ask_knowledge）
    pub(crate) dialog_flags: crate::ui::dialog_flags::DialogFlags,
    show_monitor_panel: bool, // 监控面板
    show_ai_panel: bool,

    /// 终端视口搜索(当前屏缓冲，不含卷动历史)
    /// 打开查找条后首帧聚焦输入框
    /// 终端搜索（Ctrl+F）状态（P1c 收编）
    pub(crate) terminal_search: crate::ui::terminal_search::TerminalSearchState,
    show_sftp_panel: bool, // SFTP 文件浏览器
    show_port_forward_panel: bool,
    /// 上次已同步 SFTP 列表的终端标签索引(切换标签时重置远端浏览状态)
    sftp_last_tab: Option<usize>,
    port_forward_last_tab: Option<usize>,
    /// 监控面板绑定的终端标签(切换标签时重新绑定当前 SSH 会话)
    monitor_last_tab: Option<usize>,

    /// 新建会话表单
    new_session_form: crate::ui::session_form::NewSessionForm,
    /// 编辑会话表单
    edit_session_form: crate::ui::session_form::EditSessionForm,
    sidebar_search_query: String,
    sidebar_filter: String,
    session_sort_by: SessionSortBy,

    /// 片段排序方式
    /// 变量输入对话框
    /// `show_fragment_vars_dialog` 确认后的行为(见 [`FragmentVarsCompletion`])
    /// 快速片段选择器
    /// 失焦 ⌘K / Ctrl+K 统一命令面板（#162）。聚焦时 Ctrl+K 仍进 PTY。

    monitor_panel: MonitorPanel,
    ai_panel: AiPanel,
    sftp_panel: SftpPanel,
    port_forward_panel: PortForwardPanel,
    credential_panel: CredentialPanel,
    cloud_sync_panel: CloudSyncPanel,
    team_service: TeamService,
    team_login_form: TeamLoginForm,
    team_settings_dialog: TeamSettingsState,


    agent_install_copied: bool,
    audit_timeline: AuditTimeline,
    audit_timeline_host_filter: String,
    audit_timeline_outcome_filter: Option<TimelineOutcome>,
    /// 「问：我们怎么……」对话框

    ask_knowledge_query: String,
    ask_knowledge_hits: Vec<KnowledgeHit>,
    ask_knowledge_searched: bool,
    /// 拦截无命中时预填给 AI 的问题
    pending_ask_fallback_question: Option<String>,
    /// 待用户确认写入个人库的候选
    /// 最近一次已提示的候选命令(防刷屏)
    last_candidate_offer_command: String,
    /// 历史记录后待弹出的成功路径候选(下一帧有 ctx 时弹出)
    deferred_candidate_toast: Option<FragmentCandidate>,

    /// 「填写片段变量」模态里用户可编辑的完整命令行
    /// 连接就绪后要插入的片段(标签索引、片段 id、命令)
    /// 下一次片段插入是否只放进输入行(「用到终端」)，不执行。

    /// 主题管理器
    theme_manager: ThemeManager,
    /// Vault / 审计等应用设置
    app_settings: AppSettings,
    audit_logger: AuditLogger,

    /// 网络断开后是否自动重连(偏好设置，§1.4)
    auto_reconnect_enabled: bool,
    /// 终端等宽字体预设(偏好设置 → 终端)。`terminal_font_family` 非空时被覆盖。
    terminal_font_preset: crate::platform::TerminalFontPreset,
    /// 本机等宽家族名。空字符串表示用预设。
    terminal_font_family: String,
    /// 终端字号 px(偏好设置 → 外观；Ctrl+滚轮 仍可临时缩放单窗格)
    terminal_font_size: f32,
    /// ≥10MB 上传：待用户选择 SCP 或 ZMODEM 的本地路径
    large_upload_pending_path: Option<std::path::PathBuf>,

    command_history: CommandHistory,
    command_history_overlay: CommandHistoryOverlay,
    ssh_import_dialog: SshConfigImportDialog,
    foreign_import_dialog: ForeignImportDialog,
    ssh_config_candidates: Vec<SshConfigCandidate>,
    ssh_config_path: std::path::PathBuf,
    ssh_import_banner_dismissed: bool,
    title_ssh_import_dismissed: bool,
    /// macOS 系统菜单栏(`muda` / NSMenu)
    #[cfg(target_os = "macos")]
    native_menu: Option<crate::platform::macos_menu::NativeAppMenu>,
    session_log_settings: SessionLogSettings,
    session_log_dialog: SessionLogDialog,
    postmortem_dialog: crate::ui::postmortem_dialog::PostmortemDialog,
    /// 在飞的复盘生成任务（#67）：通道 + 取消位 + 标题素材 + 引用锚点 + **跨帧累加正文**。
    pending_postmortem_rx: Option<(
        std::sync::mpsc::Receiver<crate::core::ai_client::ChatEvent>,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        String,
        String,
        Vec<String>,
        String, // acc：Empty 时必须连同已收 Delta 一起放回，否则下一帧丢缓冲
    )>,
    team_members_dialog: TeamMembersDialog,
    help_docs_dialog: HelpDocsDialog,
    session_log_enabled: bool,
    default_keepalive_enabled: bool,
    default_keepalive_interval_secs: u32,
    default_keepalive_count_max: u8,

    /// FUNCTIONAL_SPEC §1.3.4：Delete 删除会话前的确认 `(session_id, display_name)`
    delete_session_confirm: Option<(String, String)>,
    /// §2.3.5：关闭仍连接/握手中的标签前确认
    close_tab_confirm_idx: Option<usize>,
    /// #392：标签右键「重命名」——待改名的 tab 索引与草稿。
    pending_tab_rename: Option<usize>,
    tab_rename_draft: String,
    /// 本地快捷提示引擎(非服务器强制边界)。与 `cmd-audit-local` 模块共享同一份（#121）。
    cmd_audit_engine: std::sync::Arc<std::sync::Mutex<CmdAuditEngine>>,
    /// 敏感命令二次确认(标签索引、命令、匹配详情)
    cmd_audit_confirm: Option<CmdAuditConfirmState>,
    /// AI「用到终端」危险命令红框确认（issue #249）。
    ai_danger_confirm: Option<AiDangerConfirmState>,
    /// 审计拦截后待插入的合规片段(配合 `ToastAction::InsertSuggestedSnippet`)
    /// 命令审计 Agent 列表(用于终端降级横幅)
    cmd_audit_agents: Vec<crate::core::team::CmdAuditAgent>,
    cmd_audit_agents_at: Option<Instant>,
    cmd_audit_agents_error: String,
    /// `false` when agents API returns 404 (未部署)
    cmd_audit_agents_supported: bool,
    /// 批量多机 SSH 执行
    batch_exec_dialog: BatchExecDialog,
    batch_exec_rx: Option<std::sync::mpsc::Receiver<Vec<BatchExecRow>>>,
    /// v2 Agent 多机执行结果：(command, rows, intent, rationale, gate_level, gate_armed, fail_fast)
    agent_batch_rx: Option<std::sync::mpsc::Receiver<(String, Vec<BatchExecRow>, String, String, String, bool, bool)>>,
    /// UI 卡顿 watchdog(本地报告)
    hang_reporter: HangReporter,
    /// 统一 Toast(所有用户可见通知走这里)
    active_toast: Option<ActiveToast>,
    /// 输出 Trigger 冷却：`rule_id → 上次触发`（防高速输出刷屏）。
    output_trigger_cooldown: std::collections::HashMap<String, Instant>,
    /// GUI 自动化：首帧按会话名自动连接(`MISTTERM_AUTO_CONNECT`)
    pending_auto_connect_session: Option<String>,
    /// 启动参数里的 `ssh://` 链接（浏览器点链接打开 Mist 时），首帧处理。
    pending_ssh_url: Option<Result<crate::core::ssh_url::SshUrl, String>>,
    /// 设置里「ssh:// 链接」一项的状态（打开设置时查一次）。
    pub(crate) ssh_url_handler_status: Option<crate::platform::url_handler::HandlerStatus>,
}

/// AI「用到终端」危险命令确认（与 cmd_audit 独立；产品规则表见 agent::danger）。
#[derive(Clone)]
struct AiDangerConfirmState {
    tab_idx: usize,
    command: String,
    reason_zh: String,
    reason_en: String,
    targets: Vec<String>,
}

/// 命令确认弹窗状态(本地快捷提示或服务器侧策略)
#[derive(Clone)]
struct CmdAuditConfirmState {
    tab_idx: usize,
    command: String,
    audit: CmdAuditResult,
    source: CmdAuditSource,
    /// 服务器侧可选放行令牌
    approve_token: String,
    started: Instant,
    /// 确认后只把命令放进输入行、不执行(「用到终端」)。
    insert_only: bool,
    /// 手敲行回车被扣住时所在窗格：确认后只对该窗格补发 `\r`(而不是重发整条命令)。
    typed_enter_pane: Option<usize>,
    /// 发送序列指定的窗格。`Some` 时确认后用 `send_line`，不走当前活动窗格，也不广播。
    target_pane: Option<usize>,
}

/// 正在把一条发送序列按行写入某一个窗格。
struct SequenceReplay {
    sequence_id: String,
    name: String,
    mark: u64,
    lines: Vec<String>,
    next: usize,
    delay: Duration,
    not_before: Instant,
    holding_confirm: bool,
}

fn server_audit_detail(ev: &ServerAuditEvent) -> String {
    if !ev.message.is_empty() {
        ev.message.clone()
    } else if !ev.rule.is_empty() {
        ev.rule.clone()
    } else {
        String::new()
    }
}

fn server_audit_body(cmd_preview: &str, detail: &str) -> String {
    match (cmd_preview.is_empty(), detail.is_empty()) {
        (true, true) => String::new(),
        (false, true) => cmd_preview.to_string(),
        (true, false) => detail.to_string(),
        (false, false) => format!("{cmd_preview} — {detail}"),
    }
}

/// `(匹配 Agent 用的主机名, JSONL 里的目标主机)`。本机 shell 记为 `local`。
fn session_exec_endpoint(manager: &crate::core::SessionManager, session_id: &str) -> (String, String) {
    if crate::core::session::is_local_session_id(session_id) {
        return ("local".to_string(), "local".to_string());
    }
    let Some(session) = manager.get_session(session_id) else {
        return (String::new(), String::new());
    };
    let host = session.host.clone();
    let target = if session.port == crate::core::session::DEFAULT_SSH_PORT {
        host.clone()
    } else {
        format!("{}:{}", host, session.port)
    };
    (host, target)
}

impl MistTermApp {
    /// 拦截后尝试推一条合规片段：有命中则带「用到终端」+(团队来源时)「存到个人库」。
    /// 无命中：短提示「团队库里没有匹配」+ 可选「问 AI」。
    fn notify_block_with_compliant_suggestion(
        &mut self,
        ctx: &egui::Context,
        tab_idx: usize,
        blocked_command: &str,
        title: String,
        body: String,
    ) {
        let team = self.team_service.team_fragments_as_stats();
        let personal = self.fragment_state.fragment_manager.list().to_vec();
        let env = self.suggestion_env_for_tab(tab_idx);
        let suggestion = suggest_compliant_after_block_with_env(
            blocked_command,
            &team,
            &personal,
            Some(&env),
        );
        let Some(suggestion) = suggestion else {
            let tip = crate::i18n::tr(ctx, "Nothing matched in the team library", "团队库里没有匹配");
            let text = if body.is_empty() {
                tip.to_string()
            } else {
                format!("{body} · {tip}")
            };
            self.pending_ask_fallback_question = Some(format!(
                "{} {}",
                crate::i18n::tr(ctx, "How do we safely replace:", "我们怎么安全替代："),
                blocked_command.trim()
            ));
            let (secondary, secondary_label) =
                if let Some(cand) = candidate_from_failed_command(blocked_command, &personal) {
                    self.last_candidate_offer_command = cand.command.clone();
                    self.fragment_state.pending_fragment_candidate = Some(cand);
                    (
                        Some(ToastAction::ConfirmSaveCandidate),
                        Some(crate::i18n::tr(ctx, "Save as snippet", "保存为片段")),
                    )
                } else {
                    (None, None)
                };
            self.push_dual_action_toast_titled(
                ToastKind::Error,
                title,
                text,
                ToastAction::AskAiFallback,
                crate::i18n::tr(ctx, "Ask AI (not team knowledge)", "问 AI（非团队知识）"),
                secondary,
                secondary_label,
            );
            return;
        };
        let source_label = match suggestion.source {
            "team" => crate::i18n::tr(ctx, "Team snippet", "团队片段"),
            _ => crate::i18n::tr(ctx, "Personal snippet", "个人片段"),
        };
        let frag_title = crate::i18n::fragment_display_title(ctx, &suggestion.fragment);
        let anchor = format!("fragment:{}", suggestion.fragment.id);
        let text = if body.is_empty() {
            format!("{source_label}「{frag_title}」 · {anchor}")
        } else {
            format!("{body} · {source_label}「{frag_title}」 · {anchor}")
        };
        self.fragment_state.pending_suggested_snippet = Some((tab_idx, suggestion.fragment));
        // 团队片段：次要「存到个人库」沉底；个人命中已在库中，不再提供沉底。
        let (secondary, secondary_label) = if suggestion.source == "team" {
            (
                Some(ToastAction::SaveSuggestedSnippet),
                Some(crate::i18n::tr(ctx, "Save to library", "存到个人库")),
            )
        } else {
            (None, None)
        };
        self.push_dual_action_toast_titled(
            ToastKind::Error,
            title,
            text,
            ToastAction::InsertSuggestedSnippet,
            crate::i18n::tr(ctx, "Use in terminal", "用到终端"),
            secondary,
            secondary_label,
        );
    }

    fn suggestion_env_for_tab(&self, tab_idx: usize) -> SuggestionEnvContext {
        let Some(tab) = self.tabs.get(tab_idx) else {
            return SuggestionEnvContext::default();
        };
        let Some(pane) = tab.active_pane() else {
            return SuggestionEnvContext::default();
        };
        let Some(session) = self.session_manager.get_session(&pane.session_id) else {
            return SuggestionEnvContext::default();
        };
        let mut env_tags = Vec::new();
        let host = session.host.clone();
        let host_key = host.split(':').next().unwrap_or(&host);
        for server in self.team_service.current_team_servers() {
            if crate::core::team::cmd_audit_host_matches(&server.host, host_key)
                || server.host.eq_ignore_ascii_case(host_key)
            {
                env_tags.extend(server.tags.clone());
            }
        }
        SuggestionEnvContext::from_session(&session.host, &session.color_tag, &env_tags)
    }

    fn offer_fragment_candidate_toast(&mut self, ctx: &egui::Context, cand: FragmentCandidate) {
        if cand.command == self.last_candidate_offer_command {
            return;
        }
        self.last_candidate_offer_command = cand.command.clone();
        let reason = match cand.reason {
            crate::core::FragmentCandidateReason::FailedPath => {
                crate::i18n::tr(ctx, "From failed / blocked path", "来自失败/拦截路径")
            }
            crate::core::FragmentCandidateReason::SuccessPath => {
                crate::i18n::tr(ctx, "Frequent successful path", "来自常用成功路径")
            }
        };
        let preview = command_preview(&cand.command, 80);
        self.fragment_state.pending_fragment_candidate = Some(cand);
        self.push_action_toast_titled(
            ToastKind::Info,
            crate::i18n::tr(ctx, "Save as snippet?", "保存为片段?"),
            format!("{reason} · {preview}"),
            ToastAction::ConfirmSaveCandidate,
            crate::i18n::tr(ctx, "Save", "保存"),
        );
    }

    fn save_fragment_candidate(&mut self, ctx: &egui::Context, cand: &FragmentCandidate) {
        let personal = self.fragment_state.fragment_manager.list().to_vec();
        let covered = personal.iter().any(|f| {
            let a: String = f.command.split_whitespace().collect::<Vec<_>>().join(" ");
            let b: String = cand.command.split_whitespace().collect::<Vec<_>>().join(" ");
            a == b
        });
        if covered {
            self.notify_auto(
                crate::i18n::tr(ctx, "Already in personal library", "个人库已有相同命令")
                    .to_string(),
            );
            return;
        }
        let title = history_command_snippet_title(ctx, &cand.command);
        self.fragment_state.fragment_manager.add_fragment(
            title.clone(),
            cand.command.clone(),
            history_fragment_category_label(ctx),
        );
        let _ = self
            .fragment_state.fragment_manager
            .save(&FragmentManager::default_config_path());
        self.refresh_fragment_analytics_dashboard();
        self.notify_auto(format!(
            "{} {}",
            crate::i18n::tr(ctx, "Snippet saved:", "已保存片段："),
            title
        ));
    }

    /// 命令历史多选合成：至少 2 条，按时间正序换行拼成一条多行片段。
    pub(crate) fn save_composed_fragment_from_history(
        &mut self,
        ctx: &egui::Context,
        title: String,
        commands: Vec<String>,
    ) {
        let lines: Vec<String> = commands
            .into_iter()
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .collect();
        if lines.len() < 2 {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "A snippet needs at least 2 commands",
                    "命令片段至少需要 2 条命令",
                )
                .to_string(),
            );
            return;
        }
        let body = lines.join("\n");
        let personal = self.fragment_state.fragment_manager.list().to_vec();
        let covered = personal.iter().any(|f| {
            let a: String = f.command.split_whitespace().collect::<Vec<_>>().join(" ");
            let b: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
            a == b
        });
        if covered {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Already in personal library",
                    "个人库已有相同命令片段",
                )
                .to_string(),
            );
            return;
        }
        let title = {
            let t = title.trim();
            if t.is_empty() {
                history_command_snippet_title(ctx, lines.first().map(|s| s.as_str()).unwrap_or(""))
            } else {
                t.to_string()
            }
        };
        self.fragment_state.fragment_manager.add_fragment(
            title.clone(),
            body,
            history_fragment_category_label(ctx),
        );
        let _ = self
            .fragment_state.fragment_manager
            .save(&FragmentManager::default_config_path());
        self.refresh_fragment_analytics_dashboard();
        self.notify_auto(format!(
            "{} {}（{}）",
            crate::i18n::tr(ctx, "Snippet saved:", "已保存片段："),
            title,
            crate::i18n::tr(ctx, "multi-line", "多行")
        ));
    }

    pub(crate) fn open_ask_knowledge_dialog(&mut self) {
        self.ask_knowledge_searched = false;
        self.ask_knowledge_hits.clear();
        if self.ask_knowledge_query.is_empty() && !self.fragment_state.fragment_search_query.is_empty() {
            self.ask_knowledge_query = self.fragment_state.fragment_search_query.clone();
        }
        self.dialog_flags.ask_knowledge = true;
    }

    fn run_ask_knowledge_search(&mut self) {
        let q = self.ask_knowledge_query.clone();
        let team = self.team_service.team_fragments_as_stats();
        let personal = self.fragment_state.fragment_manager.list().to_vec();
        let env = self
            .active_tab
            .map(|i| self.suggestion_env_for_tab(i))
            .unwrap_or_default();
        let docs = self.fetch_team_doc_hits_soft(&q);
        self.ask_knowledge_hits = retrieve_team_knowledge(
            &q,
            &team,
            &personal,
            &docs,
            Some(&env),
            8,
        );
        self.ask_knowledge_searched = true;
    }

    /// 把当前登录团队交给 AI 面板，供排障时只读召回 MistDocs。未登录则关闭召回。
    fn sync_ai_runbook_search(&mut self) {
        let ctx = if self.team_service.is_logged_in() {
            self.team_service
                .state
                .current_team_id
                .clone()
                .filter(|id| !id.trim().is_empty())
                .map(|team_id| RunbookSearchContext {
                    api_base: self.team_service.api_base(),
                    team_id,
                })
        } else {
            None
        };
        self.ai_panel.set_runbook_search(ctx);
    }

    fn fetch_team_doc_hits_soft(&self, query: &str) -> Vec<DocSearchHit> {
        let cleaned = clean_ask_intent(query);
        if cleaned.is_empty() || !self.team_service.is_logged_in() {
            return Vec::new();
        }
        let Some(team_id) = self.team_service.state.current_team_id.clone() else {
            return Vec::new();
        };
        let Some(access) = self.team_service.current_access_token() else {
            return Vec::new();
        };
        let Ok(client) = crate::core::team::TeamClient::new(&self.team_service.api_base()) else {
            return Vec::new();
        };
        match client.search_team_docs(&access, &team_id, &cleaned, 8) {
            Ok(Some(resp)) => resp
                .items
                .into_iter()
                .map(|i| DocSearchHit {
                    id: i.id,
                    title: i.title,
                    excerpt: i.excerpt,
                    slug: i.slug,
                    score: i.score,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// display-link 点击错误码的自动召回（#90 后续）：
    /// attach 错误码为上下文 + 预填排查问题并自动发送；
    /// `send_message` 内部的 `schedule_runbook_recall` 会以附件为 query 触发 #66 召回，
    /// 卡片直接出现在消息上。未登录团队时召回返回空（现有行为，不额外报错）。
    pub(crate) fn runbook_recall_for_errno(&mut self, errno: &str, ctx: &egui::Context) {
        let errno = errno.trim();
        if errno.is_empty() {
            return;
        }
        self.ai_panel
            .attach_context(format!("命中错误码：{errno}（来自终端输出点击）"));
        let lang = crate::i18n::language(ctx);
        let question = match lang {
            crate::i18n::UiLanguage::Zh => format!("这个错误码 {errno} 怎么排查？"),
            crate::i18n::UiLanguage::En => format!("How do I troubleshoot error {errno}?"),
        };
        self.ai_panel.queue_model_fallback_question_and_send(&question);
        if self.ensure_right_dock_allowed_or_warn(ctx) {
            self.open_right_dock_panel(ActiveRightDock::Ai);
        }
    }

    pub(crate) fn open_ai_with_model_fallback(&mut self, ctx: &egui::Context, question: &str) {
        let q = question.trim();
        if q.is_empty() {
            return;
        }
        self.ai_panel.queue_model_fallback_question_and_send(q);
        self.ai_panel.focus_draft_input(ctx);
        if self.ensure_right_dock_allowed_or_warn(ctx) {
            self.open_right_dock_panel(ActiveRightDock::Ai);
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "No team hit — asking AI (not team knowledge)",
                    "暂无团队知识，已改问 AI（非团队知识）",
                )
                .to_string(),
            );
        }
    }

    /// 将拦截建议沉底到个人库(按命令去重；复制变量定义)。
    /// `true` = 新写入；`false` = 个人库已有相同命令。
    fn save_suggested_snippet_to_personal(
        &mut self,
        fragment: &FragmentStats,
    ) -> (bool, String) {
        let norm: String = fragment
            .command
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let already = self.fragment_state.fragment_manager.get_all().iter().any(|f| {
            let fc: String = f.command.split_whitespace().collect::<Vec<_>>().join(" ");
            fc == norm
        });
        if already {
            return (false, fragment.title.clone());
        }
        let mut tags = fragment.tags.clone();
        if !tags.iter().any(|t| t == "from-team") {
            tags.push("from-team".to_string());
        }
        let category = if fragment.category.trim().is_empty() {
            "team".to_string()
        } else {
            fragment.category.clone()
        };
        let title = fragment.title.clone();
        self.fragment_state.fragment_manager.add_fragment_with_all(
            title.clone(),
            fragment.command.clone(),
            category,
            tags,
            fragment.variables.clone(),
        );
        let _ = self
            .fragment_state.fragment_manager
            .save(&FragmentManager::default_config_path());
        self.audit_logger.record(
            AuditEvent::new(
                AuditCategory::Fragment,
                "fragment.save_from_suggestion",
                AuditOutcome::Success,
            )
            .with_resource(&fragment.id)
            .with_detail(serde_json::json!({ "title": title })),
        );
        (true, title)
    }
}

/// 同一时刻最多保留一层的业务弹窗；打开任一层前先收起其它层。
#[derive(Clone, Copy, PartialEq, Eq)]
enum BusinessDialog {
    Preferences,
    SnippetLibrary,
    CommandHistory,
    PasteHistory,
    RuleManager,
    TeamFragmentEditor,
    CredentialEditor,
}

impl MistTermApp {
    /// FUNCTIONAL_SPEC §8.2：窗口宽度 ≥ 此值视为「宽屏」，左侧可自动展开、右侧 dock 可打开
    const RESP_LAYOUT_WIDE_MIN_PX: f32 = 1200.0;
    /// §8.2：宽度 **小于** 此值为「窄屏」，左侧连接栏自动折叠且关闭所有右侧 dock
    const RESP_LAYOUT_NARROW_LT_PX: f32 = 800.0;

    /// 片段变量类弹窗：正文 / 单行输入 / 按钮统一字号(egui 默认 Body 往往偏大)
    /// 应用当前主题(由 ThemeManager 统一管理；同主题重复调用为 no-op)。
    /// 样式真正重写时统一丢弃终端布局缓存，避免主题切换残影。
    fn apply_current_theme(&mut self, ctx: &egui::Context) {
        if self.theme_manager.apply_theme(ctx) {
            self.clear_terminal_visual_layout_caches();
        }
    }

    fn clear_terminal_visual_layout_caches(&mut self) {
        for tab in &mut self.tabs {
            for pane in &mut tab.panes {
                pane.terminal.invalidate_visual_layout_cache();
            }
        }
    }

    fn apply_terminal_font_size_to_all_terminals(&mut self) {
        for tab in &mut self.tabs {
            for pane in tab.panes_mut() {
                pane.terminal.set_font_size(self.terminal_font_size);
            }
        }
    }

    fn terminal_font_selection(&self) -> crate::platform::TerminalFontSelection {
        if self.terminal_font_family.trim().is_empty() {
            crate::platform::TerminalFontSelection::preset(self.terminal_font_preset)
        } else {
            crate::platform::TerminalFontSelection::family(self.terminal_font_family.trim())
        }
    }

    fn poll_deferred_terminal_font(&mut self, ctx: &egui::Context) {
        if crate::platform::take_deferred_terminal_font_apply() {
            self.apply_terminal_font_preferences(ctx);
        } else if crate::platform::terminal_font_apply_deferred() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    fn apply_terminal_font_preferences(&mut self, ctx: &egui::Context) {
        crate::platform::configure_terminal_font(ctx, &self.terminal_font_selection());
        // 字体族变更后重刷 TextStyle，确保界面比例字体仍指向统一 CJK 族。
        if self.theme_manager.invalidate_and_apply(ctx) {
            self.clear_terminal_visual_layout_caches();
        }
        self.apply_terminal_font_size_to_all_terminals();
        ctx.request_repaint();
    }

    fn new_terminal_view(&self) -> TerminalView {
        let mut terminal = TerminalView::new();
        terminal.set_font_size(self.terminal_font_size);
        // #401 方案 B：连接后是否向远端 shell 注入目录上报钩子（偏好可关）。
        terminal.set_shell_hook_enabled(self.app_settings.shell_integration_hook);
        // 与偏好开关、发送门闩、输出触发、display-link 共用同一 registry（#117 / #119 / #120 / #121）。
        // 关模块 = 之后各窗格都不再收到对应钩子。
        terminal.set_module_registry(std::sync::Arc::clone(&self.module_registry));
        terminal
    }

    // ── 通用 UI 辅助函数(统一字体大小和间距，按设计规范固定值) ──

    /// 表单字段标签(见 [`crate::ui::chrome::form_field_label`])
    fn ui_field_label(ui: &mut egui::Ui, theme: &crate::ui::theme::Theme, text: &str) {
        crate::ui::chrome::form_field_label(ui, theme, text);
    }

    /// 单行表单输入(可读占位符 + 统一输入框样式)
    fn ui_form_singleline(
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
        id: &str,
        text: &mut String,
        hint: &str,
        desired_width: f32,
        password: bool,
    ) {
        crate::ui::chrome::form_singleline_field_boxed(
            ui,
            theme,
            ui.make_persistent_id(id),
            text,
            hint,
            desired_width,
            password,
        );
    }

    /// 端口输入(与其它单行框同款样式，避免 DragValue 默认灰底)
    fn ui_form_port(
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
        id: &str,
        port_str: &mut String,
        port: &mut u16,
        desired_width: f32,
    ) {
        let response = crate::ui::chrome::form_singleline_field_boxed(
            ui,
            theme,
            ui.make_persistent_id(id),
            port_str,
            "22",
            desired_width,
            false,
        );
        if response.changed() {
            let trimmed = port_str.trim();
            if let Ok(p) = trimmed.parse::<u16>() {
                *port = p.clamp(1, 65535);
            } else if trimmed.is_empty() {
                *port = 22;
                *port_str = "22".to_string();
            }
        }
    }

    fn format_reconnect_status(ctx: &egui::Context, s: crate::core::ReconnectStatus) -> String {
        use crate::i18n::{language, UiLanguage};
        match language(ctx) {
            UiLanguage::En => match s {
                crate::core::ReconnectStatus::GaveUp { max_attempts } => {
                    format!("Disconnected; auto-reconnect stopped after {max_attempts} attempts.")
                }
                crate::core::ReconnectStatus::Scheduled {
                    delay_secs,
                    attempt,
                    max_attempts,
                } => format!(
                    "Disconnected; auto-reconnect in {delay_secs}s ({attempt}/{max_attempts})."
                ),
            },
            UiLanguage::Zh => match s {
                crate::core::ReconnectStatus::GaveUp { max_attempts } => {
                    format!("连接已断开；自动重连已达 {max_attempts} 次上限")
                }
                crate::core::ReconnectStatus::Scheduled {
                    delay_secs,
                    attempt,
                    max_attempts,
                } => format!("连接已断开，{delay_secs} 秒后将自动重连({attempt}/{max_attempts})"),
            },
        }
    }

    /// 创建新的应用实例
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // fc-list / 扫盘可能要几秒。先丢到后台，首帧和偏好下拉都不要等它。
        crate::platform::start_system_mono_font_scan();
        let app_settings = AppSettings::load();
        // #313：首帧前就同步进程级语言，避免会话日志注解落成英文 skipped。
        crate::i18n::set_process_language(app_settings.ui_language);
        crate::core::local_dir::set_configured(&app_settings.default_local_dir);
        let show_onboarding_help = !app_settings.onboarding_help_shown;
        let team_service = TeamService::new(app_settings.team.clone());
        let boot_loc = crate::i18n::Locale::from(app_settings.ui_language);
        let audit_logger = AuditLogger::new(app_settings.audit.clone());
        let mut session_manager = SessionManager::new();
        let boot_diagnostics = session_manager.take_load_diagnostics().join("；");
        let sessions = session_manager.list_sessions();

        // 自动选择第一个会话
        let selected_session_id = sessions.first().map(|s| s.id.clone());

        // Load market cache first, then init fragments from market or fallback to defaults
        let _market_cache = crate::core::market::MarketFragmentCache::load();

        let cmd_audit_engine =
            std::sync::Arc::new(std::sync::Mutex::new(CmdAuditEngine::new()));
        let output_trigger_rules = crate::modules::output_trigger::OutputTriggerStore::load();
        let display_link_rules = crate::modules::display_link::DisplayLinkStore::load();
        let cmd_audit_personal_rules =
            crate::core::cmd_audit_personal::CmdAuditPersonalStore::load();
        // 个人层启动即加载（方案 §6-1）：团队 sync 不覆盖，这里先把磁盘上的个人规则喂给引擎。
        cmd_audit_personal_rules.sync_to_engine(&cmd_audit_engine);
        let module_registry = {
            let reg = std::sync::Arc::new(crate::capability::ModuleRegistry::with_modules(
                crate::modules::builtin_modules_full(
                    std::sync::Arc::clone(&cmd_audit_engine),
                    output_trigger_rules.clone(),
                    display_link_rules.clone(),
                ),
            ));
            reg.sync_effective_disabled(&app_settings.disabled_modules);
            reg
        };

        let mut app = Self {
            session_manager,
            fragment_state: crate::ui::fragment_state::FragmentState::new(&_market_cache),
            send_replay: None,
            pending_terminal_copy: None,
            selected_session_id,
            sidebar_collapsed: false,
            activity_rail_collapsed: false,
            window_decorated_applied: None,
            sidebar_width: layout_util::default_sidebar_width(&cc.egui_ctx),
            sidebar_user_dismissed_responsive: false,
            connection_list_opened_once: false,
            last_responsive_layout_band: None,
            tabs: Vec::new(),
            active_tab: None,
            tab_strip_scroll_x: 0.0,
            tab_strip_synced_active: None,
            action_bus: crate::ui::action::ActionBus::new(),
            status_message: String::new(),
            module_registry,
            output_trigger_rules,
            rule_manager_dialog: crate::ui::rule_manager_dialog::RuleManagerDialog::default(),
            display_link_rules: display_link_rules.clone(),
            cmd_audit_personal_rules,
            prev_viewport_focused: true,
            prev_viewport_occluded: false,
            pending_foreground_reconnect: None,
            pending_new_tab_cwd: None,
            pending_inherit_cwd: Vec::new(),
            crash_notice: crate::core::crash_reporter::take_startup_notice(),
            update_ui: update::UpdateUi::new(app_settings.update.channel),
            pref_vault_token_draft: String::new(),
            pref_local_dir_draft: None,
            right_dock_outer_left_x: None,
            dialog_flags: crate::ui::dialog_flags::DialogFlags::default(),
            show_monitor_panel: false,
            show_ai_panel: false,
            terminal_search: crate::ui::terminal_search::TerminalSearchState::default(),
            show_sftp_panel: false,
            show_port_forward_panel: false,
            sftp_last_tab: None,
            port_forward_last_tab: None,
            monitor_last_tab: None,
            monitor_panel: MonitorPanel::new(),
            ai_panel: AiPanel::new(),
            sftp_panel: SftpPanel::new(),
            port_forward_panel: PortForwardPanel::new(),
            credential_panel: CredentialPanel::new(),
            cloud_sync_panel: CloudSyncPanel::new(),
            team_service,
            team_login_form: TeamLoginForm::default(),
            team_settings_dialog: TeamSettingsState::default(),
            agent_install_copied: false,
            audit_timeline: AuditTimeline::new(),
            audit_timeline_host_filter: String::new(),
            audit_timeline_outcome_filter: None,
            ask_knowledge_query: String::new(),
            ask_knowledge_hits: Vec::new(),
            ask_knowledge_searched: false,
            pending_ask_fallback_question: None,
            last_candidate_offer_command: String::new(),
            deferred_candidate_toast: None,
            new_session_form: crate::ui::session_form::NewSessionForm::new(boot_loc),
            edit_session_form: crate::ui::session_form::EditSessionForm::new(boot_loc),
            sidebar_search_query: String::new(),
            sidebar_filter: "all".to_string(),
            session_sort_by: SessionSortBy::default(),
            theme_manager: ThemeManager::load(),
            app_settings,
            audit_logger,
            delete_session_confirm: None,
            close_tab_confirm_idx: None,
            pending_tab_rename: None,
            tab_rename_draft: String::new(),
            cmd_audit_engine,
            cmd_audit_confirm: None,
            ai_danger_confirm: None,
            cmd_audit_agents: Vec::new(),
            cmd_audit_agents_at: None,
            cmd_audit_agents_error: String::new(),
            cmd_audit_agents_supported: true,
            batch_exec_dialog: BatchExecDialog::default(),
            batch_exec_rx: None,
            agent_batch_rx: None,
            hang_reporter: HangReporter::start_default(),
            active_toast: None,
            output_trigger_cooldown: std::collections::HashMap::new(),
            pending_auto_connect_session: None,
            pending_ssh_url: None,
            ssh_url_handler_status: None,
            auto_reconnect_enabled: false,
            terminal_font_preset: crate::platform::TerminalFontPreset::default(),
            terminal_font_family: String::new(),
            terminal_font_size: crate::platform::DEFAULT_TERMINAL_FONT_SIZE,
            large_upload_pending_path: None,
            command_history: CommandHistory::new(),
            command_history_overlay: CommandHistoryOverlay::default(),
            ssh_import_dialog: SshConfigImportDialog::default(),
            foreign_import_dialog: ForeignImportDialog::default(),
            ssh_config_candidates: Vec::new(),
            ssh_config_path: default_ssh_config_path(),
            ssh_import_banner_dismissed: false,
            title_ssh_import_dismissed: false,
            #[cfg(target_os = "macos")]
            native_menu: None,
            session_log_settings: SessionLogSettings::default(),
            session_log_dialog: SessionLogDialog::default(),
            postmortem_dialog: crate::ui::postmortem_dialog::PostmortemDialog::default(),
            pending_postmortem_rx: None,
            team_members_dialog: TeamMembersDialog::default(),
            help_docs_dialog: HelpDocsDialog::default(),
            session_log_enabled: true,
            default_keepalive_enabled: true,
            default_keepalive_interval_secs: 30,
            default_keepalive_count_max: 3,
        };
        // 片段已经不在了（本机删掉的个人片段，或任一团队缓存里都找不到的团队片段），快捷键一并清掉。
        {
            let personal = &app.fragment_state.fragment_manager;
            let team_cache = &app.team_service.cache;
            let removed = app.fragment_state.fragment_shortcut_store.prune_missing(|id| {
                personal.get_by_id(id).is_some()
                    || team_cache
                        .by_team
                        .values()
                        .any(|list| list.iter().any(|f| f.id == id))
            });
            if removed > 0 {
                let _ = app.fragment_state.fragment_shortcut_store.save();
            }
        }

        if let Some(storage) = cc.storage {
            if let Some(p) =
                eframe::get_value::<MistTermUiPersist>(storage, MISTTERM_UI_STORAGE_KEY)
            {
                app.sidebar_width = layout_util::clamp_sidebar_width(p.sidebar_width);
                if p.connection_list_opened_once {
                    app.sidebar_collapsed = p.sidebar_collapsed;
                    app.sidebar_user_dismissed_responsive = p.sidebar_user_dismissed_responsive;
                } else {
                    app.sidebar_collapsed = false;
                    app.sidebar_user_dismissed_responsive = false;
                }
                app.connection_list_opened_once = true;
                app.auto_reconnect_enabled = p.auto_reconnect_enabled;
                app.terminal_font_preset = p.terminal_font_preset;
                app.terminal_font_family = p.terminal_font_family.trim().to_string();
                app.terminal_font_size =
                    crate::platform::clamp_terminal_font_size(p.terminal_font_size);
                app.session_sort_by = p.session_sort_by;
                app.session_log_enabled = p.session_log_enabled;
                app.default_keepalive_enabled = p.default_keepalive_enabled;
                app.default_keepalive_interval_secs = p.default_keepalive_interval_secs;
                app.default_keepalive_count_max = p.default_keepalive_count_max;
                app.session_log_settings.retention_days = if p.session_log_retention_days == 0 {
                    DEFAULT_RETENTION_DAYS
                } else {
                    p.session_log_retention_days
                };
                app.session_log_settings.include_ansi = p.session_log_include_ansi;
                app.ssh_import_banner_dismissed = p.ssh_import_banner_dismissed;
                app.activity_rail_collapsed = p.activity_rail_collapsed;
            }
        }
        app.connection_list_opened_once = true;
        app.session_log_settings.enabled = app.session_log_enabled;
        {
            let base = app.session_log_settings.base_dir.clone();
            let days = app.session_log_settings.retention_days;
            spawn_cleanup_old_logs(base, days);
        }
        app.refresh_ssh_config_candidates();
        if app.team_service.is_logged_in() {
            app.configure_team_audit_sink();
            app.apply_cmd_audit_cache_for_current_team();
            // 异步拉取团队详情，避免启动时阻塞 UI 线程；UI 渲染期间会先用本地缓存(current_team_detail = None 时回退到 state 名字)。
            app.team_service.spawn_refresh_current_team_detail();
            app.team_service.spawn_cmd_audit_sync();
            let released =
                crate::core::team::release_residual_fragment_locks_blocking(&mut app.team_service);
            if released > 0 {
                log::info!("released {released} residual team fragment lock(s) at startup");
            }
        }

        crate::platform::configure_terminal_font(&cc.egui_ctx, &app.terminal_font_selection());
        app.apply_terminal_font_size_to_all_terminals();

        // GUI 自动化：启动后首帧自动连接已保存会话(仅 MISTTERM_GUI_AUTOMATION=1 时生效)
        if crate::ui::sftp_panel::SftpPanel::gui_automation_enabled() {
            if let Ok(name) = std::env::var("MISTTERM_AUTO_CONNECT") {
                let name = name.trim().to_string();
                if !name.is_empty() {
                    app.pending_auto_connect_session = Some(name);
                }
            }
        }

        // 浏览器里点 ssh:// 链接：系统把链接作为参数传进来
        app.pending_ssh_url = std::env::args()
            .skip(1)
            .find(|a| a.trim().to_ascii_lowercase().starts_with("ssh://"))
            .map(|a| crate::core::ssh_url::parse_ssh_url(&a));

        // 启动诊断 / 字体问题走 Toast；不再显示「就绪」。
        if !boot_diagnostics.is_empty() {
            app.notify_warn(boot_diagnostics);
        }
        if !crate::platform::cjk_font_loaded() {
            app.notify_warn(
                boot_loc
                    .tr(
                        "CJK fonts not loaded; Chinese may render as boxes",
                        "未加载中文字体，界面中文可能显示为方框",
                    )
                    .to_string(),
            );
        }
        // 视觉验收：`MIST_DEMO_TOAST=1` 启动时展示各级别标题+正文 Toast(不写进正式产品路径)。
        if std::env::var_os("MIST_DEMO_TOAST").is_some() {
            let demo = std::env::var("MIST_DEMO_TOAST").unwrap_or_default();
            let kind = demo.trim().to_ascii_lowercase();
            match kind.as_str() {
                "warn" => app.notify_warn_titled(
                    boot_loc.tr("Warning demo", "警告演示"),
                    boot_loc.tr(
                        "Amber background + title/body layout",
                        "琥珀色底 + 标题/正文布局",
                    ),
                ),
                "info" => app.notify_info_titled(
                    boot_loc.tr("Notice demo", "提示演示"),
                    boot_loc.tr(
                        "Accent background + title/body layout",
                        "主题色底 + 标题/正文布局",
                    ),
                ),
                "success" => app.push_toast_titled(
                    ToastKind::Success,
                    boot_loc.tr("Success demo", "完成演示"),
                    boot_loc.tr(
                        "Green background + title/body layout",
                        "绿色底 + 标题/正文布局",
                    ),
                ),
                _ => app.notify_error_titled(
                    boot_loc.tr(
                        "Server policy: command blocked",
                        "服务器策略：该命令被禁止",
                    ),
                    "cat /etc/shadow — block",
                ),
            }
        }

        if show_onboarding_help {
            app.help_docs_dialog.open_page(HelpPage::Onboarding);
            app.app_settings.onboarding_help_shown = true;
            let _ = app.app_settings.save();
        }

        app
    }

    fn with_cmd_audit<R>(&self, f: impl FnOnce(&CmdAuditEngine) -> R) -> R {
        let engine = self
            .cmd_audit_engine
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        f(&engine)
    }

    fn with_cmd_audit_mut<R>(&self, f: impl FnOnce(&mut CmdAuditEngine) -> R) -> R {
        let mut engine = self
            .cmd_audit_engine
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        f(&mut engine)
    }

    /// 用户回车 / 片段即将写入 PTY 前的本地裁决（#121）。
    ///
    /// 先问 enabled 模块的 `on_before_send`。`cmd-audit-local` 关闭时不再用本地规则
    /// 拦截、确认或告警；服务器 `MIST_AUDIT` 不经过这里。
    /// 调用时不能持有 `cmd_audit_engine` 的锁：钩子内部会再锁同一把。
    fn local_audit_for_send(&self, command: &str) -> CmdAuditResult {
        let verdict = self
            .module_registry
            .on_before_send(&crate::capability::BeforeSendCtx { text: command });
        let enabled = self
            .module_registry
            .is_enabled(crate::modules::cmd_audit_local::MODULE_ID);
        let engine_audit = if enabled {
            self.with_cmd_audit(|engine| engine.check(command))
        } else {
            crate::modules::cmd_audit_local::allow_audit()
        };
        crate::modules::cmd_audit_local::decide_local_send(verdict, enabled, engine_audit)
    }

    fn apply_cmd_audit_cache_for_current_team(&mut self) {
        let Some(tid) = self.team_service.state.current_team_id.as_deref() else {
            return;
        };
        if let Some(payload) = CmdAuditCacheStore::load().payload_for_team(tid) {
            // 启动时的同步常因团队服务正忙被跳过；用 apply_cached 让下一帧空闲时立刻补拉。
            self.with_cmd_audit_mut(|engine| engine.apply_cached(payload));
        }
    }

    fn persist_cmd_audit_cache(&self, team_id: &str, payload: &crate::core::CmdAuditSyncPayload) {
        let mut store = CmdAuditCacheStore::load();
        store.upsert_team(team_id, payload);
        if let Err(e) = store.save() {
            log::warn!("cmd_audit cache save failed: {}", e);
        }
    }

    fn configure_team_audit_sink(&mut self) {
        if !self.team_service.is_logged_in() {
            self.app_settings.audit.http.team_id.clear();
            return;
        }
        self.app_settings.audit.http.enabled = true;
        self.app_settings.audit.http.url = self.team_service.audit_events_url();
        if let Some(tok) = self.team_service.current_access_token() {
            self.app_settings.audit.http.bearer_token = tok;
        }
        self.app_settings.audit.http.team_id = self
            .team_service
            .state
            .current_team_id
            .clone()
            .unwrap_or_default();
        self.audit_logger
            .update_settings(self.app_settings.audit.clone());
    }

    fn report_cmd_audit_alert_to_team(
        &self,
        command: &str,
        audit: &CmdAuditResult,
        action_taken: &str,
    ) {
        let Some(team_id) = self.team_service.state.current_team_id.as_deref() else {
            return;
        };
        let (matched_rule, match_level) = audit
            .matches
            .first()
            .map(|m| (m.rule_id.clone(), m.level.clone()))
            .unwrap_or_else(|| (String::new(), "unknown".into()));
        self.team_service.spawn_cmd_audit_report_alert(
            team_id,
            CmdAuditAlertRequest {
                command: command.to_string(),
                matched_rule,
                match_level,
                action_taken: action_taken.to_string(),
            },
        );
    }

    fn record_cmd_audit_event(
        &mut self,
        action: &str,
        command: &str,
        audit: &CmdAuditResult,
        outcome: AuditOutcome,
    ) {
        let preview = command_preview(command, 200);
        let matches: Vec<serde_json::Value> = audit
            .matches
            .iter()
            .map(|m| {
                serde_json::json!({
                    "rule_id": m.rule_id,
                    "source": m.source,
                    "level": m.level,
                    "message": m.message,
                    "action": format!("{:?}", m.action).to_lowercase(),
                })
            })
            .collect();
        let mut ev = AuditEvent::new(AuditCategory::Command, action, outcome).with_detail(
            serde_json::json!({
                "command_preview": preview,
                "policy_action": format!("{:?}", audit.action).to_lowercase(),
                "matches": matches,
            }),
        );
        if let Some(idx) = self.active_tab {
            if let Some(tab) = self.tabs.get(idx) {
                let sid = tab.primary_session_id();
                ev = ev.with_resource(&sid);
                if let Some(s) = self.session_manager.get_session(&sid) {
                    ev = ev.with_detail(serde_json::json!({
                        "command_preview": command_preview(command, 200),
                        "host": s.host,
                        "policy_action": format!("{:?}", audit.action).to_lowercase(),
                        "matches": matches,
                    }));
                }
            }
        }
        self.audit_logger.record(ev);

        let action_taken = match action {
            "command.confirmed" => "confirmed",
            "command.alert" => "alert",
            _ => "blocked",
        };
        self.report_cmd_audit_alert_to_team(command, audit, action_taken);
    }

    /// 将已经完成的本地/服务器审计结果写入只读内存时间线。
    /// 时间线不参与策略判定，也不通过审计 sink 回流服务端。
    fn push_timeline_entry(
        &mut self,
        tab_idx: usize,
        command: &str,
        audit: &CmdAuditResult,
        outcome: TimelineOutcome,
        note: &str,
    ) {
        let host = self
            .tabs
            .get(tab_idx)
            .map(|tab| tab.primary_session_id())
            .and_then(|sid| self.session_manager.get_session(&sid))
            .map(|session| {
                if session.port == crate::core::session::DEFAULT_SSH_PORT {
                    session.host.clone()
                } else {
                    format!("{}:{}", session.host, session.port)
                }
            })
            .unwrap_or_default();
        let rule = audit
            .matches
            .first()
            .map(|matched| matched.rule_id.clone())
            .unwrap_or_else(|| format!("{:?}", audit.action).to_lowercase());
        let detail = audit
            .matches
            .first()
            .map(|matched| matched.message.clone())
            .unwrap_or_default();
        let note = if detail.is_empty() {
            note.to_string()
        } else {
            format!("{}: {}", note, detail)
        };
        let ts = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        self.audit_timeline.push(TimelineEntry::new(
            &ts,
            host,
            command_preview(command, 200),
            outcome,
            rule,
            note,
        ));
    }

    pub(crate) fn open_audit_timeline_dialog(&mut self) {
        self.dialog_flags.audit_timeline = true;
    }

    pub(crate) fn open_agent_install_dialog(&mut self) {
        self.agent_install_copied = false;
        self.dialog_flags.agent_install = true;
    }

    /// 经命令审计后发送到指定标签的 PTY(拦截/确认在 UI 层处理)。
    pub(crate) fn send_audited_command_at(
        &mut self,
        ctx: &egui::Context,
        tab_idx: usize,
        command: &str,
    ) -> CommandSendResult {
        self.audited_command_at(ctx, tab_idx, None, command, false)
    }

    /// 「用到终端」：同样先过命令审计(拦截/确认照旧)，通过后只把命令放进输入行，不执行。
    pub(crate) fn insert_audited_command_at(
        &mut self,
        ctx: &egui::Context,
        tab_idx: usize,
        command: &str,
    ) -> CommandSendResult {
        self.audited_command_at(ctx, tab_idx, None, command, true)
    }

    /// 多行命令放进终端就会被逐行执行，所以不放：复制到剪贴板并说明。
    fn notify_multiline_not_inserted(&mut self, ctx: &egui::Context, command: &str) {
        ctx.copy_text(command.to_string());
        self.notify_auto(
            crate::i18n::tr(
                ctx,
                "This command has several lines; putting it in the terminal would run it line by line. Copied to the clipboard instead.",
                "这条命令有多行，放进终端会被一行一行直接执行，所以没有放进去，已复制到剪贴板。",
            )
            .to_string(),
        );
    }

    fn audited_command_at(
        &mut self,
        ctx: &egui::Context,
        tab_idx: usize,
        pane_idx: Option<usize>,
        command: &str,
        insert_only: bool,
    ) -> CommandSendResult {
        if tab_idx >= self.tabs.len() {
            return CommandSendResult::NotConnected;
        }
        let Some(pane) = self.tabs.get(tab_idx).and_then(|t| match pane_idx {
            Some(i) => t.panes.get(i),
            None => t.active_pane(),
        }) else {
            return CommandSendResult::NotConnected;
        };
        if !pane.terminal.is_connected() {
            return CommandSendResult::NotConnected;
        }
        let audit = self.local_audit_for_send(command);
        match audit.action {
            CmdAuditAction::Block => {
                self.record_cmd_audit_event(
                    "command.blocked",
                    command,
                    &audit,
                    AuditOutcome::Denied,
                );
                self.push_timeline_entry(
                    tab_idx,
                    command,
                    &audit,
                    TimelineOutcome::Blocked,
                    "local policy",
                );
                let hint = audit
                    .matches
                    .first()
                    .map(|m| m.message.as_str())
                    .unwrap_or("");
                let title = crate::i18n::tr(
                    ctx,
                    "Local check: command blocked",
                    "本地检查：该命令被禁止",
                )
                .to_string();
                let body = format!(
                    "{}{}",
                    command_preview(command, 80),
                    if hint.is_empty() {
                        String::new()
                    } else {
                        format!(" — {hint}")
                    },
                );
                self.notify_block_with_compliant_suggestion(
                    ctx, tab_idx, command, title, body,
                );
                return CommandSendResult::Blocked(audit);
            }
            CmdAuditAction::Confirm => {
                self.cmd_audit_confirm = Some(CmdAuditConfirmState {
                    tab_idx,
                    command: command.to_string(),
                    audit: audit.clone(),
                    source: CmdAuditSource::Local,
                    approve_token: String::new(),
                    started: Instant::now(),
                    insert_only,
                    typed_enter_pane: None,
                    target_pane: pane_idx,
                });
                return CommandSendResult::NeedsConfirm {
                    command: command.to_string(),
                    audit,
                };
            }
            CmdAuditAction::Alert => {
                self.record_cmd_audit_event(
                    "command.alert",
                    command,
                    &audit,
                    AuditOutcome::Success,
                );
                self.push_timeline_entry(
                    tab_idx,
                    command,
                    &audit,
                    TimelineOutcome::Allowed,
                    "local alert",
                );
            }
            CmdAuditAction::Allow => {
                self.push_timeline_entry(
                    tab_idx,
                    command,
                    &audit,
                    TimelineOutcome::Allowed,
                    "local policy",
                );
            }
        }
        let pane = self.tabs.get_mut(tab_idx).and_then(|t| match pane_idx {
            Some(i) => t.panes.get_mut(i),
            None => t.active_pane_mut(),
        });
        if let Some(pane) = pane {
            if insert_only {
                if let Err(e) = pane.terminal.insert_command_text(command) {
                    if e == TerminalView::ERR_INSERT_MULTILINE {
                        self.notify_multiline_not_inserted(ctx, command);
                    } else {
                        self.notify_error(format!(
                            "{} {}",
                            crate::i18n::tr(ctx, "Insert failed:", "插入失败："),
                            localize_terminal_insert_fragment_error(ctx, &e)
                        ));
                    }
                    return CommandSendResult::NotConnected;
                }
            } else if pane_idx.is_some() {
                pane.terminal.send_line(command);
            } else {
                pane.terminal.send_command(command);
            }
        }
        CommandSendResult::Sent
    }

    pub(crate) fn send_audited_command_active(
        &mut self,
        ctx: &egui::Context,
        command: &str,
    ) -> CommandSendResult {
        let Some(idx) = self.active_tab else {
            return CommandSendResult::NotConnected;
        };
        self.send_audited_command_at(ctx, idx, command)
    }


    /// AI「用到终端」：危险命令先红框确认；默认只填入输入行、不自动回车（无自动发送偏好时）。
    fn handle_ai_apply_to_terminal(&mut self, ctx: &egui::Context, cmd: String) {
        let Some(idx) = self.active_tab else {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "No active terminal tab; cannot run command",
                    "无活动终端标签，无法执行命令",
                )
                .to_string(),
            );
            return;
        };
        if self.tabs.get(idx).is_none() {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "No active terminal tab; cannot run command",
                    "无活动终端标签，无法执行命令",
                )
                .to_string(),
            );
            return;
        }
        if TerminalView::is_multiline_command(&cmd) {
            self.notify_multiline_not_inserted(ctx, &cmd);
            ctx.request_repaint();
            return;
        }
        if let Some(hit) = crate::core::assess_ai_terminal_danger(&cmd) {
            self.ai_danger_confirm = Some(AiDangerConfirmState {
                tab_idx: idx,
                command: cmd,
                reason_zh: hit.reason_zh.to_string(),
                reason_en: hit.reason_en.to_string(),
                targets: hit.targets,
            });
            ctx.request_repaint();
            return;
        }
        self.finish_ai_apply_to_terminal(ctx, idx, &cmd);
    }

    /// 危险确认通过后，或无害命令：再走本地审计；通过后只填入、不回车。
    fn finish_ai_apply_to_terminal(&mut self, ctx: &egui::Context, idx: usize, cmd: &str) {
        let audit = self.local_audit_for_send(cmd);
        match self.insert_audited_command_at(ctx, idx, cmd) {
            CommandSendResult::Sent => {
                self.record_cmd_audit_event(
                    "command.ai_suggested",
                    cmd,
                    &audit,
                    crate::core::AuditOutcome::Success,
                );
                self.notify_auto(inserted_command_status_message(ctx, cmd));
            }
            CommandSendResult::Blocked(_) | CommandSendResult::NeedsConfirm { .. } => {}
            CommandSendResult::NotConnected => {
                self.notify_auto(
                    crate::i18n::tr(
                        ctx,
                        "No active terminal tab; cannot run command",
                        "无活动终端标签，无法执行命令",
                    )
                    .to_string(),
                );
            }
        }
        ctx.request_repaint();
    }

    fn confirm_ai_danger(&mut self, ctx: &egui::Context, proceed: bool) {
        let Some(state) = self.ai_danger_confirm.take() else {
            return;
        };
        if !proceed {
            return;
        }
        // 用户已确认危险：仍尊重本地 Block；Confirm 视为已确认，直接填入。
        let audit = self.local_audit_for_send(&state.command);
        if matches!(audit.action, CmdAuditAction::Block) {
            let hint = audit
                .matches
                .first()
                .map(|m| m.message.as_str())
                .unwrap_or("");
            let title = crate::i18n::tr(
                ctx,
                "Local check: command blocked",
                "本地检查：该命令被禁止",
            )
            .to_string();
            let body = format!(
                "{}{}",
                command_preview(&state.command, 80),
                if hint.is_empty() {
                    String::new()
                } else {
                    format!(" — {hint}")
                },
            );
            self.record_cmd_audit_event(
                "command.blocked",
                &state.command,
                &audit,
                AuditOutcome::Denied,
            );
            self.notify_block_with_compliant_suggestion(
                ctx,
                state.tab_idx,
                &state.command,
                title,
                body,
            );
            return;
        }
        let pane = self
            .tabs
            .get_mut(state.tab_idx)
            .and_then(|t| t.active_pane_mut());
        let Some(pane) = pane else {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "No active terminal tab; cannot run command",
                    "无活动终端标签，无法执行命令",
                )
                .to_string(),
            );
            return;
        };
        if !pane.terminal.is_connected() {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "No active terminal tab; cannot run command",
                    "无活动终端标签，无法执行命令",
                )
                .to_string(),
            );
            return;
        }
        match pane.terminal.insert_command_text(&state.command) {
            Ok(()) => {
                self.record_cmd_audit_event(
                    "command.ai_suggested",
                    &state.command,
                    &audit,
                    AuditOutcome::Success,
                );
                self.notify_auto(inserted_command_status_message(ctx, &state.command));
            }
            Err(e) if e == TerminalView::ERR_INSERT_MULTILINE => {
                self.notify_multiline_not_inserted(ctx, &state.command);
            }
            Err(e) => {
                self.notify_error(format!(
                    "{} {}",
                    crate::i18n::tr(ctx, "Insert failed:", "插入失败："),
                    localize_terminal_insert_fragment_error(ctx, &e)
                ));
            }
        }
    }

    fn confirm_cmd_audit(&mut self, ctx: &egui::Context, proceed: bool) {
        let Some(state) = self.cmd_audit_confirm.take() else {
            return;
        };
        if proceed {
            if matches!(state.source, CmdAuditSource::Local) {
                self.record_cmd_audit_event(
                    "command.confirmed",
                    &state.command,
                    &state.audit,
                    AuditOutcome::Success,
                );
                self.push_timeline_entry(state.tab_idx, &state.command, &state.audit, TimelineOutcome::Confirmed, "command.confirmed");
            } else {
                self.push_timeline_entry(
                    state.tab_idx,
                    &state.command,
                    &state.audit,
                    TimelineOutcome::Confirmed,
                    "server policy",
                );
            }
            if let Some(pane_idx) = state.typed_enter_pane {
                // 手敲行已在远端输入行里，只补发被扣住的回车。
                if let Some(pane) = self
                    .tabs
                    .get_mut(state.tab_idx)
                    .and_then(|t| t.panes.get_mut(pane_idx))
                {
                    pane.terminal.set_pending_capture_outcome("confirmed");
                    pane.terminal.release_typed_enter();
                }
                return;
            }
            let send_as_line = state.target_pane.is_some() && !state.insert_only;
            // 序列确认按窗格上的标记找回去，避免确认框打开期间关掉前面的标签后写错会话。
            let pane = if send_as_line {
                let mark = self.send_replay.as_ref().map(|replay| replay.mark);
                let located = mark.and_then(|mark| self.find_replay_pane(mark));
                located.and_then(|(tab_idx, pane_idx)| {
                    self.tabs
                        .get_mut(tab_idx)
                        .and_then(|tab| tab.panes.get_mut(pane_idx))
                })
            } else {
                self.tabs
                    .get_mut(state.tab_idx)
                    .and_then(|tab| tab.active_pane_mut())
            };
            if let Some(pane) = pane {
                // 服务器侧 confirm：可选先发放行令牌，再重发原命令(选项 A)。
                if matches!(state.source, CmdAuditSource::Server) && !state.approve_token.is_empty()
                {
                    let approve = format!("MIST_AUDIT_APPROVE\t{}", state.approve_token);
                    if send_as_line {
                        pane.terminal.send_line(&approve);
                    } else {
                        pane.terminal.send_command(&approve);
                    }
                }
                if state.insert_only {
                    if pane.terminal.insert_command_text(&state.command).is_ok() {
                        self.notify_auto(inserted_command_status_message(ctx, &state.command));
                    }
                } else if send_as_line {
                    pane.terminal.send_line(&state.command);
                    self.notify_auto(terminal_command_status_message(ctx, &state.command));
                } else {
                    pane.terminal.send_command(&state.command);
                    self.notify_auto(terminal_command_status_message(ctx, &state.command));
                }
            }
        } else if matches!(state.source, CmdAuditSource::Local) {
            if let Some(pane_idx) = state.typed_enter_pane {
                // 取消手敲行：清掉远端输入行里已逐键发出的字符。
                if let Some(pane) = self
                    .tabs
                    .get_mut(state.tab_idx)
                    .and_then(|t| t.panes.get_mut(pane_idx))
                {
                    pane.terminal.discard_typed_line();
                }
            }
            self.record_cmd_audit_event(
                "command.cancelled",
                &state.command,
                &state.audit,
                AuditOutcome::Denied,
            );
            self.push_timeline_entry(state.tab_idx, &state.command, &state.audit, TimelineOutcome::Blocked, "command.cancelled");
            if let Some(pane_idx) = state.typed_enter_pane {
                self.record_interactive_now(state.tab_idx, pane_idx, &state.command, "cancelled");
            }
        }
        self.note_sequence_after_confirm(ctx, proceed);
    }

    fn note_sequence_after_confirm(&mut self, ctx: &egui::Context, proceeded: bool) {
        let holding = self
            .send_replay
            .as_ref()
            .is_some_and(|replay| replay.holding_confirm);
        if !holding {
            return;
        }
        if !proceeded {
            self.stop_send_sequence(ctx, true);
            return;
        }
        let delay = self
            .send_replay
            .as_ref()
            .map(|replay| replay.delay)
            .unwrap_or_default();
        if let Some(replay) = self.send_replay.as_mut() {
            replay.holding_confirm = false;
            replay.next = replay.next.saturating_add(1);
            replay.not_before = Instant::now() + delay;
        }
        self.pump_send_sequence(ctx);
    }

    fn active_connected_pane(&self) -> Option<(usize, usize)> {
        let tab_idx = self.active_tab?;
        let tab = self.tabs.get(tab_idx)?;
        let pane_idx = tab.active_pane;
        let connected = tab
            .panes
            .get(pane_idx)
            .is_some_and(|pane| pane.terminal.is_connected());
        if connected {
            Some((tab_idx, pane_idx))
        } else {
            None
        }
    }

    fn clear_replay_mark(&mut self, mark: u64) {
        if mark == 0 {
            return;
        }
        for tab in &mut self.tabs {
            for pane in &mut tab.panes {
                if pane.terminal.replay_mark() == mark {
                    pane.terminal.set_replay_mark(0);
                }
            }
        }
    }

    fn find_replay_pane(&self, mark: u64) -> Option<(usize, usize)> {
        if mark == 0 {
            return None;
        }
        for (tab_idx, tab) in self.tabs.iter().enumerate() {
            for (pane_idx, pane) in tab.panes.iter().enumerate() {
                if pane.terminal.replay_mark() == mark {
                    return Some((tab_idx, pane_idx));
                }
            }
        }
        None
    }

    fn stop_send_sequence(&mut self, ctx: &egui::Context, notify: bool) {
        let Some(replay) = self.send_replay.take() else {
            return;
        };
        self.clear_replay_mark(replay.mark);
        if notify {
            self.notify_info(
                crate::i18n::tr(ctx, "Send sequence stopped", "发送序列已停止").to_string(),
            );
        }
    }

    fn start_send_sequence(&mut self, ctx: &egui::Context, id: &str) {
        let Some(seq) = self.fragment_state.send_sequences.get(id).cloned() else {
            self.notify_info(
                crate::i18n::tr(ctx, "Sequence was deleted", "这条发送序列已删除").to_string(),
            );
            return;
        };
        let lines = crate::core::sequence_lines(&seq.body);
        if lines.is_empty() {
            self.notify_info(
                crate::i18n::tr(ctx, "Add at least one line", "至少写一行").to_string(),
            );
            return;
        }
        let Some((tab_idx, pane_idx)) = self.active_connected_pane() else {
            self.notify_info(
                crate::i18n::tr(
                    ctx,
                    "Connect a session first, then send the sequence to that pane",
                    "请先连接会话，再把发送序列发到这个窗格",
                )
                .to_string(),
            );
            return;
        };
        if let Some(prev) = self.send_replay.take() {
            self.clear_replay_mark(prev.mark);
        }
        let mark = crate::core::alloc_replay_mark();
        if let Some(pane) = self
            .tabs
            .get_mut(tab_idx)
            .and_then(|tab| tab.panes.get_mut(pane_idx))
        {
            pane.terminal.set_replay_mark(mark);
        }
        let delay_ms = seq.delay_ms.min(crate::core::MAX_DELAY_MS);
        self.send_replay = Some(SequenceReplay {
            sequence_id: seq.id,
            name: seq.name.clone(),
            mark,
            lines,
            next: 0,
            delay: Duration::from_millis(u64::from(delay_ms)),
            not_before: Instant::now(),
            holding_confirm: false,
        });
        self.notify_info(format!(
            "{} \"{}\"",
            crate::i18n::tr(ctx, "Sending sequence", "正在发送序列"),
            seq.name
        ));
        self.pump_send_sequence(ctx);
    }

    fn pump_send_sequence(&mut self, ctx: &egui::Context) {
        loop {
            let snapshot = {
                let Some(replay) = self.send_replay.as_ref() else {
                    return;
                };
                if replay.holding_confirm {
                    None
                } else if replay.next >= replay.lines.len() {
                    Some((
                        true,
                        replay.name.clone(),
                        replay.mark,
                        String::new(),
                        Duration::ZERO,
                        Instant::now(),
                    ))
                } else {
                    Some((
                        false,
                        String::new(),
                        replay.mark,
                        replay.lines[replay.next].clone(),
                        replay.delay,
                        replay.not_before,
                    ))
                }
            };
            let Some((finished, name, mark, line, delay, not_before)) = snapshot else {
                if self.cmd_audit_confirm.is_some() {
                    ctx.request_repaint_after(Duration::from_millis(200));
                } else {
                    self.stop_send_sequence(ctx, true);
                }
                return;
            };
            if finished {
                self.send_replay = None;
                self.clear_replay_mark(mark);
                self.notify_info(format!(
                    "{} \"{name}\"",
                    crate::i18n::tr(ctx, "Send sequence finished", "发送序列已发完")
                ));
                return;
            }
            let now = Instant::now();
            if now < not_before {
                ctx.request_repaint_after(not_before.saturating_duration_since(now));
                return;
            }
            if self.cmd_audit_confirm.is_some() {
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
            let Some((tab_idx, pane_idx)) = self.find_replay_pane(mark) else {
                self.stop_send_sequence(ctx, true);
                return;
            };
            let result = if line.trim().is_empty() {
                self.write_sequence_enter(tab_idx, pane_idx)
            } else {
                self.audited_command_at(ctx, tab_idx, Some(pane_idx), &line, false)
            };
            match result {
                CommandSendResult::Sent => {
                    if let Some(replay) = self.send_replay.as_mut() {
                        replay.next = replay.next.saturating_add(1);
                        replay.not_before = Instant::now() + delay;
                    }
                    if delay.is_zero() {
                        continue;
                    }
                    ctx.request_repaint_after(delay);
                    return;
                }
                CommandSendResult::NeedsConfirm { .. } => {
                    if let Some(replay) = self.send_replay.as_mut() {
                        replay.holding_confirm = true;
                    }
                    return;
                }
                CommandSendResult::Blocked(_) => {
                    self.stop_send_sequence(ctx, true);
                    return;
                }
                CommandSendResult::NotConnected => {
                    self.stop_send_sequence(ctx, true);
                    return;
                }
            }
        }
    }

    fn write_sequence_enter(&mut self, tab_idx: usize, pane_idx: usize) -> CommandSendResult {
        let Some(pane) = self
            .tabs
            .get_mut(tab_idx)
            .and_then(|tab| tab.panes.get_mut(pane_idx))
        else {
            return CommandSendResult::NotConnected;
        };
        if !pane.terminal.is_connected() {
            return CommandSendResult::NotConnected;
        }
        pane.terminal.send_line("");
        CommandSendResult::Sent
    }

    /// 手敲命令回车前的本地命令审计：终端扣住回车并交出整行，这里按策略放行 / 拦截 / 弹确认。
    /// 同时为下一帧设置各窗格是否需要扣住回车(策略未生效或偏好关闭时完全不影响原回车行为)。
    fn process_typed_enter_audit(&mut self, ctx: &egui::Context) {
        let preference = self.app_settings.audit.interactive_pty_capture;
        let module_on = self
            .module_registry
            .is_enabled(crate::modules::cmd_audit_local::MODULE_ID);
        let engine_on = self.with_cmd_audit(|engine| engine.is_active());
        let gate = crate::core::interactive_exec::interactive_typed_enter_gate(
            preference,
            module_on,
            engine_on,
        );
        let local_active =
            crate::core::interactive_exec::local_policy_active(module_on, engine_on);
        let server_known = preference
            && self.team_service.is_logged_in()
            && self.cmd_audit_agents_supported
            && self.cmd_audit_agents_at.is_some()
            && self.cmd_audit_agents_error.is_empty();
        let mut pending: Vec<(usize, usize, String)> = Vec::new();
        for (tab_idx, tab) in self.tabs.iter_mut().enumerate() {
            for (pane_idx, pane) in tab.panes.iter_mut().enumerate() {
                pane.terminal.set_typed_enter_gate(gate);
                // 未登录、策略未生效时不要为每个窗格克隆会话 id。
                if preference && (local_active || server_known) {
                    let sid = pane.session_id.clone();
                    let (host, target) = session_exec_endpoint(&self.session_manager, &sid);
                    let server = server_known
                        && Self::cmd_audit_agent_available_for_host(&self.cmd_audit_agents, &host);
                    if crate::core::interactive_exec::interactive_capture_active(
                        preference,
                        local_active,
                        server,
                    ) {
                        pane.terminal
                            .set_interactive_capture(true, &sid, &target);
                    } else if pane.terminal.interactive_capture_is_on() {
                        pane.terminal.set_interactive_capture(false, "", "");
                    }
                } else if pane.terminal.interactive_capture_is_on() {
                    pane.terminal.set_interactive_capture(false, "", "");
                }
                if let Some(line) = pane.terminal.take_typed_enter_request() {
                    pending.push((tab_idx, pane_idx, line));
                }
            }
        }
        if !preference {
            // 开关关闭：已经扣住的回车也直接发出，不再查规则。
            for (tab_idx, pane_idx, _) in pending {
                if let Some(pane) = self
                    .tabs
                    .get_mut(tab_idx)
                    .and_then(|t| t.panes.get_mut(pane_idx))
                {
                    pane.terminal.release_typed_enter();
                }
            }
            return;
        }
        for (tab_idx, pane_idx, command) in pending {
            let audit = self.local_audit_for_send(&command);
            match audit.action {
                CmdAuditAction::Block => {
                    self.record_cmd_audit_event(
                        "command.blocked",
                        &command,
                        &audit,
                        AuditOutcome::Denied,
                    );
                    self.push_timeline_entry(
                        tab_idx,
                        &command,
                        &audit,
                        TimelineOutcome::Blocked,
                        "local policy",
                    );
                    let hint = audit
                        .matches
                        .first()
                        .map(|m| m.message.as_str())
                        .unwrap_or("");
                    let title = crate::i18n::tr(
                        ctx,
                        "Local check: command blocked",
                        "本地检查：该命令被禁止",
                    )
                    .to_string();
                    let body = format!(
                        "{}{}",
                        command_preview(&command, 80),
                        if hint.is_empty() {
                            String::new()
                        } else {
                            format!(" — {hint}")
                        },
                    );
                    self.notify_block_with_compliant_suggestion(
                        ctx, tab_idx, &command, title, body,
                    );
                    // 不发回车，并清掉远端输入行(字符已逐键发出)，避免与下一次输入拼接。
                    if let Some(pane) = self
                        .tabs
                        .get_mut(tab_idx)
                        .and_then(|t| t.panes.get_mut(pane_idx))
                    {
                        pane.terminal.discard_typed_line();
                    }
                    self.record_interactive_now(tab_idx, pane_idx, &command, "blocked");
                    continue;
                }
                CmdAuditAction::Confirm => {
                    if self.cmd_audit_confirm.is_some() {
                        // 已有确认框在等，不叠加；本次回车作废，用户可稍后再按。
                        continue;
                    }
                    self.cmd_audit_confirm = Some(CmdAuditConfirmState {
                        tab_idx,
                        command,
                        audit,
                        source: CmdAuditSource::Local,
                        approve_token: String::new(),
                        started: Instant::now(),
                        insert_only: false,
                        typed_enter_pane: Some(pane_idx),
                        target_pane: None,
                    });
                    ctx.request_repaint();
                    continue;
                }
                CmdAuditAction::Alert => {
                    self.record_cmd_audit_event(
                        "command.alert",
                        &command,
                        &audit,
                        AuditOutcome::Success,
                    );
                    self.push_timeline_entry(
                        tab_idx,
                        &command,
                        &audit,
                        TimelineOutcome::Allowed,
                        "local alert",
                    );
                    self.arm_capture_outcome(tab_idx, pane_idx, "alert");
                }
                CmdAuditAction::Allow => {
                    // 放行不进内存时间线（每条手输命令都会挤掉拦截记录）。
                    // 结构化留痕在 exec_history JSONL，标签 allowed。
                    self.arm_capture_outcome(tab_idx, pane_idx, "allowed");
                }
            }
            if let Some(pane) = self
                .tabs
                .get_mut(tab_idx)
                .and_then(|t| t.panes.get_mut(pane_idx))
            {
                pane.terminal.release_typed_enter();
            }
        }
    }

    fn arm_capture_outcome(&mut self, tab_idx: usize, pane_idx: usize, outcome: &str) {
        if let Some(pane) = self
            .tabs
            .get_mut(tab_idx)
            .and_then(|t| t.panes.get_mut(pane_idx))
        {
            pane.terminal.set_pending_capture_outcome(outcome);
        }
    }

    /// 拦截 / 取消没有 PTY 输出，立刻写一条 JSONL。偏好关或审计未生效时不写。
    fn record_interactive_now(
        &mut self,
        tab_idx: usize,
        pane_idx: usize,
        command: &str,
        outcome: &str,
    ) {
        if !self.app_settings.audit.interactive_pty_capture {
            return;
        }
        let sid = self
            .tabs
            .get(tab_idx)
            .and_then(|t| t.panes.get(pane_idx))
            .map(|pane| pane.session_id.clone());
        let Some(sid) = sid else {
            return;
        };
        let (_, target) = session_exec_endpoint(&self.session_manager, &sid);
        let rec = crate::core::interactive_exec::interactive_exec_record(
            &sid,
            &target,
            command,
            outcome,
            None,
            "",
            0,
        );
        crate::core::exec_history::append_record(&rec);
    }

    fn drain_interactive_exec_records(&mut self) {
        for tab in &mut self.tabs {
            for pane in tab.panes.iter_mut() {
                for rec in pane.terminal.take_interactive_exec_records() {
                    crate::core::exec_history::append_record(&rec);
                }
            }
        }
    }

    fn poll_server_audit_from_tabs(&mut self, ctx: &egui::Context) {
        let mut pending: Vec<(usize, usize, ServerAuditEvent)> = Vec::new();
        for (tab_idx, tab) in self.tabs.iter_mut().enumerate() {
            for (pane_idx, pane) in tab.panes.iter_mut().enumerate() {
                for ev in pane.terminal.take_server_audit_events() {
                    pending.push((tab_idx, pane_idx, ev));
                }
            }
        }
        if pending.is_empty() {
            return;
        }
        for (tab_idx, pane_idx, ev) in pending {
            self.handle_server_audit_event(ctx, tab_idx, pane_idx, ev);
        }
        // Toast 在本帧 workspace 里可能已画过；下一帧再绘出。
        ctx.request_repaint();
    }

    fn handle_server_audit_event(
        &mut self,
        ctx: &egui::Context,
        tab_idx: usize,
        pane_idx: usize,
        ev: ServerAuditEvent,
    ) {
        let cmd_preview = if ev.command.is_empty() {
            String::new()
        } else {
            command_preview(&ev.command, 80)
        };
        let detail = server_audit_detail(&ev);
        match ev.action {
            CmdAuditAction::Block => {
                if let Some(pane) = self
                    .tabs
                    .get_mut(tab_idx)
                    .and_then(|t| t.panes.get_mut(pane_idx))
                {
                    pane.terminal
                        .note_server_audit_outcome(&ev.command, "blocked");
                }
                let audit = ev.to_cmd_audit_result();
                self.push_timeline_entry(
                    tab_idx,
                    &ev.command,
                    &audit,
                    TimelineOutcome::Blocked,
                    "server policy",
                );
                let title = crate::i18n::tr(
                    ctx,
                    "Server policy: command blocked",
                    "服务器策略：该命令被禁止",
                )
                .to_string();
                let body = server_audit_body(&cmd_preview, &detail);
                self.notify_block_with_compliant_suggestion(
                    ctx,
                    tab_idx,
                    &ev.command,
                    title,
                    body,
                );
            }
            CmdAuditAction::Alert => {
                if let Some(pane) = self
                    .tabs
                    .get_mut(tab_idx)
                    .and_then(|t| t.panes.get_mut(pane_idx))
                {
                    pane.terminal
                        .note_server_audit_outcome(&ev.command, "alert");
                }
                let audit = ev.to_cmd_audit_result();
                self.push_timeline_entry(
                    tab_idx,
                    &ev.command,
                    &audit,
                    TimelineOutcome::Allowed,
                    "server alert",
                );
                let title = crate::i18n::tr(
                    ctx,
                    "Server policy: command reported to team audit",
                    "服务器策略：该命令已上报团队审计",
                )
                .to_string();
                self.notify_warn_titled(title, server_audit_body(&cmd_preview, &detail));
            }
            CmdAuditAction::Confirm => {
                let command = if ev.command.is_empty() {
                    // 无命令原文时仅提示，不弹确认框
                    self.notify_warn_titled(
                        crate::i18n::tr(
                            ctx,
                            "Server policy: confirmation required",
                            "服务器策略：要求确认后才能执行",
                        ),
                        detail,
                    );
                    return;
                } else {
                    ev.command.clone()
                };
                let audit = ev.to_cmd_audit_result();
                // 已有确认框时不覆盖本地确认；服务器结果用 toast 叠加提示
                if self.cmd_audit_confirm.is_some() {
                    self.notify_warn_titled(
                        crate::i18n::tr(
                            ctx,
                            "Server policy: confirmation required",
                            "服务器策略：要求确认后才能执行",
                        ),
                        server_audit_body(&command_preview(&command, 80), &detail),
                    );
                    return;
                }
                self.cmd_audit_confirm = Some(CmdAuditConfirmState {
                    tab_idx,
                    command,
                    audit,
                    source: CmdAuditSource::Server,
                    approve_token: ev.token,
                    started: Instant::now(),
                    insert_only: false,
                    typed_enter_pane: None,
                    target_pane: None,
                });
            }
            CmdAuditAction::Allow => {
                let audit = ev.to_cmd_audit_result();
                self.push_timeline_entry(
                    tab_idx,
                    &ev.command,
                    &audit,
                    TimelineOutcome::Allowed,
                    "server policy",
                );
            }
        }
    }

    fn poll_team_service(&mut self, ctx: &egui::Context) {
        let freq = self.cloud_sync_panel.settings.frequency_minutes;
        if self.team_service.poll(freq) {
            if self.team_service.pending_audit_login {
                self.team_service.pending_audit_login = false;
                self.audit_logger.record(AuditEvent::new(
                    AuditCategory::Auth,
                    "team.login",
                    AuditOutcome::Success,
                ));
            }
            if self.team_service.pending_audit_sync {
                self.team_service.pending_audit_sync = false;
                self.audit_logger.record(AuditEvent::new(
                    AuditCategory::Fragment,
                    "fragment.sync_pull",
                    AuditOutcome::Success,
                ));
            }
            if let Some(payload) = self.team_service.take_cmd_audit_sync_payload() {
                if let Some(tid) = self.team_service.state.current_team_id.clone() {
                    self.persist_cmd_audit_cache(&tid, &payload);
                }
                self.with_cmd_audit_mut(|engine| engine.apply_sync(payload));
            }
            if self.team_service.is_logged_in()
                && !self.team_service.is_busy()
                && self.with_cmd_audit(|engine| engine.needs_sync())
            {
                self.team_service.spawn_cmd_audit_sync();
            }
            if self.team_service.take_pending_initial_sync() {
                self.configure_team_audit_sink();
                self.cloud_sync_panel.arm_login_sync();
                self.team_service.spawn_config_sync();
                self.team_service.spawn_cmd_audit_sync();
                self.cmd_audit_agents_at = None;
                let _ = crate::core::team::release_residual_fragment_locks_blocking(
                    &mut self.team_service,
                );
            }
            if self.team_service.take_pending_vault_apply() {
                self.apply_team_vault_from_sync();
            }
            if self.team_service.pending_fragment_sync_after_config && !self.team_service.is_busy()
            {
                self.team_service.pending_fragment_sync_after_config = false;
                self.team_service.spawn_sync_current_team();
            }
            if self.team_service.auth_expired {
                self.notify_error(
                    crate::i18n::tr(
                        ctx,
                        "Team session expired — sign in again in Preferences",
                        "团队登录已过期，请在偏好设置中重新登录",
                    )
                    .to_string(),
                );
                self.team_service.auth_expired = false;
            }
            if let Some(err) = self.team_service.take_pending_notify_error() {
                self.notify_error(err);
            }
            self.poll_cmd_audit_agents(ctx);
            self.configure_team_audit_sink();
            ctx.request_repaint();
        }
        self.drive_account_sync(ctx);
    }

    fn drive_account_sync(&mut self, ctx: &egui::Context) {
        let zh = crate::i18n::language(ctx) == crate::i18n::UiLanguage::Zh;
        if let Some(rx) = self.cloud_sync_panel.take_sync_receiver() {
            match rx.try_recv() {
                Ok(outcome) => {
                    let is_error = outcome.is_error;
                    let has_conflict = outcome.has_conflict;
                    let message = outcome.message.clone();
                    self.apply_account_sync(outcome);
                    if is_error {
                        self.notify_error(message);
                    } else if has_conflict {
                        self.notify_warn(message);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.cloud_sync_panel.restore_sync_receiver(rx);
                    ctx.request_repaint_after(std::time::Duration::from_millis(200));
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let msg = if zh {
                        "同步线程已退出，本机数据未改写。"
                    } else {
                        "Sync thread exited. Local data was not changed."
                    };
                    self.cloud_sync_panel.note_sync_result(msg.to_string(), true);
                    self.notify_error(msg.to_string());
                }
            }
        }
        if self
            .cloud_sync_panel
            .should_start_auto(self.team_service.is_logged_in())
        {
            self.cloud_sync_panel.mark_auto_started();
            self.start_account_sync(zh);
        }
    }

    fn start_account_sync(&mut self, zh: bool) {
        if !self.team_service.is_logged_in() {
            self.cloud_sync_panel.set_sync_message(if zh {
                "未登录。本机 SSH 不受影响；登录团队账号后才能云同步。"
            } else {
                "Not signed in. Local SSH is unchanged; sign in to the team account to sync."
            });
            return;
        }
        let token = match self.team_service.access_token_for_api() {
            Ok(token) => token,
            Err(e) => {
                self.cloud_sync_panel.note_sync_result(e.clone(), true);
                self.notify_error(e);
                return;
            }
        };
        let user_id = self
            .team_service
            .state
            .user
            .as_ref()
            .map(|u| u.id.clone())
            .unwrap_or_default();
        let api = self.team_service.api_base();
        let sessions = self.session_manager.list_sessions().to_vec();
        let vault = self.credential_panel.vault().list();
        self.cloud_sync_panel
            .spawn_account_sync(&sessions, &vault, &api, &token, &user_id, zh);
    }

    fn apply_account_sync(&mut self, outcome: crate::core::host_sync::SyncOutcome) {
        let current = self.session_manager.list_sessions().to_vec();
        let next = if let Some(doc) = outcome.apply_hosts.as_ref() {
            crate::core::host_sync::sessions_after_sync(&current, doc, outcome.apply_creds.as_ref())
        } else if let Some(creds) = outcome.apply_creds.as_ref() {
            let doc = crate::core::host_sync::host_document_from_sessions(&current);
            crate::core::host_sync::sessions_after_sync(&current, &doc, Some(creds))
        } else {
            current
        };
        if outcome.apply_hosts.is_some() || outcome.apply_creds.is_some() {
            self.session_manager.replace_sessions(next);
        }
        if let Some(creds) = outcome.apply_creds.as_ref() {
            if let Err(e) = self
                .credential_panel
                .vault_mut()
                .replace_all(crate::core::host_sync::live_vault_credentials(creds))
            {
                let msg = format!("{}\n{e}", outcome.message);
                outcome.state.save();
                self.cloud_sync_panel.note_sync_result(msg.clone(), true);
                self.notify_error(msg);
                return;
            }
        }
        outcome.state.save();
        self.cloud_sync_panel
            .note_sync_result(outcome.message, outcome.is_error);
    }

    fn cmd_audit_agent_available_for_host(
        agents: &[crate::core::team::CmdAuditAgent],
        host: &str,
    ) -> bool {
        crate::core::team::cmd_audit_agent_available_for_host(
            agents,
            host,
            chrono::Utc::now(),
            300,
        )
    }

    fn poll_cmd_audit_agents(&mut self, ctx: &egui::Context) {
        if !self.team_service.is_logged_in() {
            self.cmd_audit_agents.clear();
            self.cmd_audit_agents_at = None;
            self.cmd_audit_agents_supported = true;
            return;
        }
        let due = self
            .cmd_audit_agents_at
            .map(|t| t.elapsed() >= Duration::from_secs(60))
            .unwrap_or(true);
        if due && !self.team_service.is_busy() {
            match crate::core::team::list_cmd_audit_agents_blocking(&mut self.team_service) {
                Ok(agents) => {
                    self.cmd_audit_agents = agents;
                    self.cmd_audit_agents_error.clear();
                    self.cmd_audit_agents_supported = true;
                }
                Err(e) => {
                    if e.contains("404") {
                        self.cmd_audit_agents.clear();
                        self.cmd_audit_agents_error.clear();
                        self.cmd_audit_agents_supported = false;
                    } else {
                        self.cmd_audit_agents_error = e;
                    }
                }
            }
            self.cmd_audit_agents_at = Some(Instant::now());
        }
        self.apply_cmd_audit_agent_availability_to_terminals(ctx);
    }

    fn apply_cmd_audit_agent_availability_to_terminals(&mut self, ctx: &egui::Context) {
        if !self.team_service.is_logged_in() || !self.cmd_audit_agents_supported {
            return;
        }
        let agents = self.cmd_audit_agents.clone();
        let polled = self.cmd_audit_agents_at.is_some();
        let mut audit_restored = false;
        for tab in &mut self.tabs {
            for pane in tab.panes_mut() {
                if !pane.terminal.is_connected() || !polled {
                    continue;
                }
                let Some(session) = self.session_manager.get_session(&pane.session_id) else {
                    continue;
                };
                let host = session.host.clone();
                let available = if !self.cmd_audit_agents_error.is_empty() {
                    continue;
                } else if agents.is_empty() {
                    false
                } else {
                    Self::cmd_audit_agent_available_for_host(&agents, &host)
                };
                if pane.terminal.set_agent_audit_available(available) == Some(true) {
                    audit_restored = true;
                }
            }
        }
        if audit_restored {
            self.notify_success(crate::i18n::tr(
                ctx,
                "Server-side command audit restored",
                "服务器侧命令审计已恢复",
            ));
        }
    }

    pub(crate) fn dismiss_agent_audit_banner_active(&mut self) {
        if let Some(idx) = self.active_tab {
            if let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) {
                pane.terminal.dismiss_agent_audit_banner();
            }
        }
    }

    pub(crate) fn active_agent_audit_banner_visible(&self) -> bool {
        let Some(idx) = self.active_tab else {
            return false;
        };
        self.tabs
            .get(idx)
            .and_then(|t| t.active_pane())
            .is_some_and(|p| p.terminal.agent_audit_banner_visible())
    }

    fn refresh_ssh_config_candidates(&mut self) {
        self.ssh_config_candidates = if self.ssh_config_path.exists() {
            parse_ssh_config_file(&self.ssh_config_path)
                .map(|r| r.candidates)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
    }

    fn ssh_pending_import_count(&self) -> usize {
        pending_imports(
            &self.ssh_config_candidates,
            self.session_manager.list_sessions(),
        )
        .len()
    }

    fn open_ssh_import_dialog(&mut self, ctx: &egui::Context) {
        // session-import 模块兜底（#122 review）：菜单/原生菜单/状态栏等任何入口统一挡住。
        if !crate::modules::session_import::SessionImportModule::import_enabled(&self.module_registry) {
            return;
        }
        if !self.ssh_config_path.exists() {
            self.notify_auto(format!(
                "{} {}",
                crate::i18n::tr(ctx, "SSH config file not found:", "未找到 SSH 配置文件："),
                self.ssh_config_path.display()
            ));
            return;
        }
        let parse = parse_ssh_config_file(&self.ssh_config_path).unwrap_or(SshConfigParseResult {
            candidates: Vec::new(),
            warnings: vec![crate::i18n::tr(
                ctx,
                "Unable to read SSH config file",
                "无法读取 SSH 配置文件",
            )
            .to_string()],
        });
        self.ssh_config_candidates = parse.candidates.clone();
        let existing = self.session_manager.list_sessions();
        let already_imported: Vec<bool> = parse
            .candidates
            .iter()
            .map(|c| is_already_imported(c, existing))
            .collect();
        if pending_imports(&parse.candidates, existing).is_empty()
            && parse.candidates.iter().any(|c| c.importable())
        {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "All importable SSH config entries already exist",
                    "所有可导入的 SSH 配置已存在",
                )
                .to_string(),
            );
        }
        self.ssh_import_dialog
            .set_candidates(parse.candidates, already_imported, parse.warnings);
    }

    fn import_ssh_indices(&mut self, ctx: &egui::Context, indices: &[usize]) {
        let existing_names: Vec<String> = self
            .session_manager
            .list_sessions()
            .iter()
            .map(|s| s.name.clone())
            .collect();
        let mut names = existing_names;
        let mut added = 0usize;
        for &i in indices {
            let Some(c) = self.ssh_import_dialog.candidates.get(i) else {
                continue;
            };
            if !c.importable() {
                continue;
            }
            let mut cfg = candidate_to_session(c, &names);
            if !self.default_keepalive_enabled {
                cfg.keepalive_enabled = false;
            } else {
                cfg.keepalive_interval_secs = self.default_keepalive_interval_secs;
                cfg.keepalive_count_max = self.default_keepalive_count_max;
            }
            cfg.keepalive_auto_reconnect = self.auto_reconnect_enabled;
            let name = cfg.name.clone();
            names.push(name.clone());
            self.session_manager.add_session(cfg);
            added += 1;
        }
        if added > 0 {
            self.audit_logger.record(
                AuditEvent::new(
                    AuditCategory::Session,
                    "session.import_ssh",
                    AuditOutcome::Success,
                )
                .with_detail(serde_json::json!({ "count": added })),
            );
            self.notify_auto(match crate::i18n::language(ctx) {
                crate::i18n::UiLanguage::En => format!("Imported {added} SSH profile(s)"),
                crate::i18n::UiLanguage::Zh => format!("已导入 {added} 个 SSH 配置"),
            });
            self.refresh_ssh_config_candidates();
        }
    }

    pub(crate) fn open_foreign_import_dialog(&mut self) {
        // session-import 模块兜底（#122 review）：统一入口挡住，避免新增 UI 绕过。
        if !crate::modules::session_import::SessionImportModule::import_enabled(&self.module_registry) {
            return;
        }
        let existing = self.session_manager.list_sessions().to_vec();
        self.foreign_import_dialog.open_dialog(&existing);
    }

    /// 把从 Xshell / FinalShell 读出的会话加进会话列表。
    fn import_foreign_candidates(
        &mut self,
        ctx: &egui::Context,
        candidates: Vec<crate::core::foreign_import::ForeignCandidate>,
    ) {
        let mut names: Vec<String> = self
            .session_manager
            .list_sessions()
            .iter()
            .map(|s| s.name.clone())
            .collect();
        let mut added = 0usize;
        let mut without_password = 0usize;
        let mut sources = std::collections::BTreeSet::new();
        for c in &candidates {
            if !c.importable()
                || crate::core::foreign_import::is_already_imported(c, self.session_manager.list_sessions())
            {
                continue;
            }
            let mut cfg = crate::core::foreign_import::candidate_to_session(c, &names);
            if !self.default_keepalive_enabled {
                cfg.keepalive_enabled = false;
            } else {
                cfg.keepalive_interval_secs = self.default_keepalive_interval_secs;
                cfg.keepalive_count_max = self.default_keepalive_count_max;
            }
            cfg.keepalive_auto_reconnect = self.auto_reconnect_enabled;
            if cfg.password.is_empty() {
                without_password += 1;
            }
            names.push(cfg.name.clone());
            sources.insert(c.source.label());
            self.session_manager.add_session(cfg);
            added += 1;
        }
        if added == 0 {
            return;
        }
        self.audit_logger.record(
            AuditEvent::new(AuditCategory::Session, "session.import_foreign", AuditOutcome::Success)
                .with_detail(serde_json::json!({
                    "count": added,
                    "source": sources.into_iter().collect::<Vec<_>>().join(","),
                })),
        );
        self.notify_auto(match crate::i18n::language(ctx) {
            crate::i18n::UiLanguage::En if without_password > 0 => format!(
                "Imported {added} session(s); {without_password} have no password yet — right-click a session → Edit to fill it in"
            ),
            crate::i18n::UiLanguage::En => format!("Imported {added} session(s)"),
            crate::i18n::UiLanguage::Zh if without_password > 0 => format!(
                "已导入 {added} 个会话；其中 {without_password} 个没有密码，请右键会话 →「编辑」填上"
            ),
            crate::i18n::UiLanguage::Zh => format!("已导入 {added} 个会话"),
        });
    }

    /// 「生成复盘」（#67）：取当前终端尾部 + AI 面板引用过的 Runbook 锚点，
    /// 后台线程跑 AI 生成 Markdown 草稿；完成后打开预览对话框。
    /// 生成失败/为空时打开预览并显示错误，不产生半截文档。
    fn start_postmortem_generation(&mut self, ctx: &egui::Context) {
        use crate::core::ai_client::{run_chat_with_key, ChatEvent, ChatMessage};
        // 终端尾部快照（当前活动 pane；无终端时报错，不开空预览）
        let Some(terminal_text) = self
            .current_terminal()
            .map(|t| t.tail_plain_text(400))
            .filter(|t| !t.trim().is_empty())
        else {
            self.notify_warn(crate::i18n::tr(
                ctx,
                "No terminal output yet — nothing to summarize.",
                "终端还没有输出，无可汇总内容。",
            ));
            return;
        };
        let Some(ai_settings) = Some(self.app_settings.ai.clone()).filter(|s| s.enabled) else {
            self.notify_warn(crate::i18n::tr(
                ctx,
                "Enable AI first to generate a postmortem draft.",
                "请先启用 AI 才能生成复盘草稿。",
            ));
            return;
        };
        let Some(api_key) = self.ai_panel.api_key_for_host(&self.app_settings) else {
            self.notify_warn(crate::i18n::tr(
                ctx,
                "Configure an AI key first.",
                "请先配置 AI Key。",
            ));
            return;
        };
        let references = self.ai_panel.referenced_runbook_anchors();
        let host = self
            .current_terminal()
            .and_then(|t| t.connection_target_text())
            .unwrap_or_default();
        let date = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        self.postmortem_dialog.set_generating(true);
        let system_prompt = crate::core::postmortem::postmortem_system_prompt();
        let messages = vec![
            ChatMessage {
                role: "system".into(),
                content: system_prompt,
            },
            ChatMessage {
                role: "user".into(),
                content: format!(
                    "以下是本次排障会话的终端输出记录，请生成复盘草稿：\n\n```\n{}\n```",
                    terminal_text
                ),
            },
        ];
        let (tx, rx) = std::sync::mpsc::channel::<ChatEvent>();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_thread = cancel.clone();
        std::thread::spawn(move || {
            run_chat_with_key(&ai_settings, &api_key, &messages, &cancel_thread, &tx, true, None);
        });
        self.pending_postmortem_rx = Some((rx, cancel, host, date, references, String::new()));
        // 生成中也打开右抽屉，显示「正在生成…」占位（#67：抽屉内嵌，非 modal）。
        if self.ensure_right_dock_allowed_or_warn(ctx) {
            self.open_right_dock_panel(ActiveRightDock::Postmortem);
        }
        ctx.request_repaint();
    }

    /// 每帧泵复盘草稿生成结果（#67）；完成后打开右抽屉预览。
    /// 累加缓冲放在 pending 元组里：Empty 时连同已收正文一起放回，跨帧不丢 Delta。
    fn poll_postmortem_generation(&mut self, ctx: &egui::Context) {
        use crate::core::ai_client::ChatEvent;
        let Some((rx, cancel, host, date, references, mut acc)) =
            self.pending_postmortem_rx.take()
        else {
            return;
        };
        let mut failed: Option<String> = None;
        loop {
            match rx.try_recv() {
                Ok(ChatEvent::Delta(chunk)) => acc.push_str(&chunk),
                Ok(ChatEvent::Finished) => break,
                Ok(ChatEvent::Failed(e)) => {
                    failed = Some(e);
                    break;
                }
                Ok(ChatEvent::Cancelled) => {
                    failed = Some("cancelled".into());
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    self.pending_postmortem_rx =
                        Some((rx, cancel, host, date, references, acc));
                    ctx.request_repaint();
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    failed = failed.or_else(|| Some("generation worker lost".into()));
                    break;
                }
            }
        }
        self.postmortem_dialog.set_generating(false);
        if self.ensure_right_dock_allowed_or_warn(ctx) {
            self.open_right_dock_panel(ActiveRightDock::Postmortem);
        }
        if let Some(err) = failed {
            // 失败：预览打开但正文为空 + 错误条，不产生半截文档。
            self.postmortem_dialog
                .open_with_draft(&host, &date, String::new(), Vec::new());
            self.postmortem_dialog.show_error(&err);
            let _ = cancel;
            return;
        }
        let markdown = acc.trim().to_string();
        if markdown.is_empty() {
            self.postmortem_dialog
                .open_with_draft(&host, &date, String::new(), Vec::new());
            self.postmortem_dialog
                .show_error("AI returned an empty draft");
            return;
        }
        self.postmortem_dialog
            .open_with_draft(&host, &date, markdown, references);
    }

    /// 宿主侧保存流程（#67）：取 UI 保存请求 → 拿登录态 → 后台建文档。
    fn poll_postmortem_save(&mut self) {
        if !self.postmortem_dialog.take_pending_save() {
            return;
        }
        if !self.team_service.is_logged_in()
            || self.team_service.state.current_team_id.is_none()
        {
            self.postmortem_dialog
                .show_error("Not logged in to a team");
            return;
        }
        let Some(token) = self.team_service.current_access_token() else {
            self.postmortem_dialog
                .show_error("Session expired — sign in again");
            return;
        };
        let api_base = self.team_service.api_base();
        let Some(team_id) = self.team_service.state.current_team_id.clone() else {
            return;
        };
        self.postmortem_dialog.begin_save_with_creds(&api_base, &token, &team_id);
    }

    /// 宿主侧保存流程辅助：无。
    fn poll_connect_audit_from_tabs(&mut self, ctx: &egui::Context) {
        let mut toast_errors: Vec<(usize, String)> = Vec::new();
        let mut toast_infos: Vec<String> = Vec::new();
        let mut display_link_sftp: Option<String> = None;
        let mut display_link_runbook: Option<String> = None;
        let mut display_link_connect: Option<String> = None;
        for (tab_idx, tab) in self.tabs.iter_mut().enumerate() {
            for pane in tab.panes.iter_mut() {
                if let Some(err) = pane.terminal.take_pending_toast_error() {
                    toast_errors.push((tab_idx, err));
                }
                if let Some(info) = pane.terminal.take_pending_toast_info() {
                    toast_infos.push(info);
                }
                // display-link 点击跳转 SFTP（#90）：收集后在循环外开面板并定位到路径。
                if display_link_sftp.is_none() {
                    display_link_sftp = pane.terminal.take_pending_display_link_sftp();
                }
                // display-link 点击错误码（#90 后续）：收集后在循环外自动召回。
                if display_link_runbook.is_none() {
                    display_link_runbook = pane.terminal.take_pending_display_link_runbook();
                }
                // display-link 右键 IP（#90 后续）：收集后在循环外预填新建连接。
                if display_link_connect.is_none() {
                    display_link_connect = pane.terminal.take_pending_display_link_connect();
                }
                if let Some((ok, host)) = pane.terminal.take_connect_audit() {
                    let is_local = pane.terminal.is_local_shell() || host == "local";
                    let action = if is_local {
                        if ok {
                            "shell.connect"
                        } else {
                            "shell.connect.failure"
                        }
                    } else if ok {
                        "connect.success"
                    } else {
                        "connect.failure"
                    };
                    let outcome = if ok {
                        AuditOutcome::Success
                    } else {
                        AuditOutcome::Failure
                    };
                    self.audit_logger.record(
                        AuditEvent::new(AuditCategory::Session, action, outcome)
                            .with_host(if is_local { "local" } else { &host })
                            .with_session(&pane.session_id),
                    );
                    if ok && !is_local {
                        self.audit_logger.record(
                            AuditEvent::new(
                                AuditCategory::Session,
                                "session.connect",
                                AuditOutcome::Success,
                            )
                            .with_host(&host)
                            .with_session(&pane.session_id),
                        );
                    }
                }
            }
        }
        for info in toast_infos {
            self.notify_info(info);
        }
        for (tab_idx, err) in toast_errors {
            // 正在看这个标签时，中央失败卡片已有重试/编辑/关闭，不再叠同文案 Toast。
            if self.active_tab == Some(tab_idx) {
                continue;
            }
            self.notify_ssh_reconnect_error(ctx, tab_idx, err);
        }
        if let Some(path) = display_link_sftp {
            self.open_display_link_sftp(ctx, &path);
        }
        // display-link 点击错误码（#90 后续）：attach 错误码 + 预填问题自动发送，
        // send_message 内部 schedule_runbook_recall 直接出卡片（未登录团队时召回自然为空）。
        if let Some(errno) = display_link_runbook {
            self.runbook_recall_for_errno(&errno, ctx);
        }
        if let Some(ip) = display_link_connect {
            // 新开连接（#90 后续）：预填 IP 到新建连接弹窗，名称留空由用户填。
            self.new_session_form.host = ip;
            self.new_session_form.name.clear();
            self.dialog_flags.new_session = true;
        }
        self.poll_connection_placeholder_actions(ctx);
        self.dismiss_stale_reconnect_toast_if_needed();
    }

    /// Connect/fail placeholder: Cancel / Retry / Edit host / Close tab / Trust host key.
    fn poll_connection_placeholder_actions(&mut self, ctx: &egui::Context) {
        use crate::ui::terminal::ConnectionPlaceholderAction;
        let mut actions: Vec<(usize, ConnectionPlaceholderAction)> = Vec::new();
        for (tab_idx, tab) in self.tabs.iter_mut().enumerate() {
            for pane in tab.panes.iter_mut() {
                let a = pane.terminal.take_connection_placeholder_action();
                if a != ConnectionPlaceholderAction::None {
                    actions.push((tab_idx, a));
                }
            }
        }
        for (tab_idx, action) in actions {
            match action {
                ConnectionPlaceholderAction::None => {}
                ConnectionPlaceholderAction::CancelConnect => {
                    if let Some(pane) = self.tabs.get_mut(tab_idx).and_then(|t| t.active_pane_mut())
                    {
                        pane.terminal.cancel_in_flight_connect(ctx);
                    }
                    self.clear_toast();
                    self.notify_info(crate::i18n::tr(
                        ctx,
                        "Connection cancelled",
                        "已取消连接",
                    ));
                }
                ConnectionPlaceholderAction::Retry => {
                    self.clear_toast();
                    self.reconnect_tab_at(ctx, tab_idx);
                }
                ConnectionPlaceholderAction::EditHost => {
                    let sid = self
                        .tabs
                        .get(tab_idx)
                        .map(|t| t.primary_session_id())
                        .unwrap_or_default();
                    if !sid.is_empty() && !crate::core::session::is_local_session_id(&sid) {
                        self.open_edit_session_dialog(&sid);
                    } else {
                        self.notify_warn(crate::i18n::tr(
                            ctx,
                            "No saved connection profile to edit",
                            "没有可编辑的连接配置",
                        ));
                    }
                }
                ConnectionPlaceholderAction::DismissTab => {
                    self.clear_toast();
                    self.request_close_tab_at(tab_idx);
                }
                ConnectionPlaceholderAction::TrustHostKey => {
                    let result = self
                        .tabs
                        .get_mut(tab_idx)
                        .and_then(|t| t.active_pane_mut())
                        .map(|pane| pane.terminal.apply_pending_host_key_trust());
                    match result {
                        Some(Ok(())) => {
                            self.clear_toast();
                            self.notify_info(crate::i18n::tr(
                                ctx,
                                "Host key trusted — reconnecting…",
                                "已信任新密钥，正在重新连接…",
                            ));
                            self.reconnect_tab_at(ctx, tab_idx);
                        }
                        Some(Err(e)) => {
                            self.notify_error(e);
                        }
                        None => {
                            self.notify_warn(crate::i18n::tr(
                                ctx,
                                "No host-key change to trust",
                                "没有可信任的主机密钥变更",
                            ));
                        }
                    }
                }
            }
        }
    }

    /// 清掉多余的「连接失败」Toast：正在看失败标签时中央卡片已够用；切到健康标签时也不再粘着。
    fn dismiss_stale_reconnect_toast_if_needed(&mut self) {
        let Some(tab_idx) = self.reconnect_toast_tab_idx() else {
            return;
        };
        let Some(active) = self.active_tab else {
            return;
        };
        if active == tab_idx {
            self.clear_toast();
            return;
        }
        let healthy = self.tabs.get(active).is_some_and(|t| t.any_connected());
        if healthy {
            self.clear_toast();
        }
    }

    /// 输出 Trigger → Toast（#89 P2 / #119）。同规则 5s 冷却，避免 `yes`/循环日志刷屏。
    /// `dedupe_key` 为空则不冷却（output-trigger 始终带规则 id）。
    fn fire_output_trigger_toast(
        &mut self,
        ctx: &egui::Context,
        session_label: &str,
        severity: crate::capability::Severity,
        text: &str,
        dedupe_key: &str,
    ) {
        const COOLDOWN: std::time::Duration = std::time::Duration::from_secs(5);
        if !dedupe_key.is_empty() {
            let now = Instant::now();
            if let Some(prev) = self.output_trigger_cooldown.get(dedupe_key) {
                if now.duration_since(*prev) < COOLDOWN {
                    return;
                }
            }
            self.output_trigger_cooldown
                .insert(dedupe_key.to_string(), now);
        }

        let spec = notifications::module_notify_toast(severity);
        let title = crate::i18n::tr(ctx, spec.title_en, spec.title_zh);
        let body = format!("{session_label}: {text}");
        self.push_toast_titled(spec.kind, title, body);
    }

    fn terminal_connect_session(
        &mut self,
        ctx: &egui::Context,
        terminal: &mut TerminalView,
        session: &SessionConfig,
        temp_key: &mut Option<TempKeyFile>,
    ) {
        self.audit_logger.record(
            AuditEvent::new(
                AuditCategory::Session,
                "shell.connect",
                AuditOutcome::Success,
            )
            .with_host(&session.host)
            .with_session(&session.id),
        );
        let resolver = SecretResolver::new(self.app_settings.vault.clone());
        let resolved = match resolver.resolve_session(session) {
            Ok(r) => r,
            Err(e) => {
                self.audit_logger.record(
                    AuditEvent::new(
                        AuditCategory::Session,
                        "connect.resolve_failed",
                        AuditOutcome::Failure,
                    )
                    .with_host(&session.host)
                    .with_session(&session.id)
                    .with_detail(serde_json::json!({ "error": e.to_string() })),
                );
                self.notify_auto(format!(
                    "{} {}",
                    crate::i18n::tr(ctx, "Failed to resolve credentials:", "解析凭据失败："),
                    crate::i18n::localize_backend_error(crate::i18n::language(ctx), &e.to_string())
                ));
                return;
            }
        };
        *temp_key = resolved.temp_key_file;
        let theme = self.theme_manager.current_theme();
        let (ka_on, ka_int, ka_max) = self.session_keepalive_params(session);
        let jump_hops = match self.resolve_proxy_jump_hops(session) {
            Ok(h) => h,
            Err(e) => {
                self.notify_auto(format!(
                    "{} {}",
                    crate::i18n::tr(ctx, "ProxyJump resolve failed:", "跳板解析失败："),
                    crate::i18n::localize_backend_error(crate::i18n::language(ctx), &e)
                ));
                return;
            }
        };
        // #177：注入会话配置的连接后恢复命令（空 = 不执行）
        terminal.set_post_connect_command(&session.post_connect_command);
        terminal.connect(
            theme,
            &session.host,
            session.port,
            &session.username,
            &resolved.password,
            &resolved.private_key_path,
            session.use_ssh_agent,
            session.auth_mode,
            ka_on,
            ka_int,
            ka_max,
            &session.proxy_jump,
            &session.proxy_command,
            jump_hops,
            parse_local_forwards_text(&session.local_forwards_text),
            parse_remote_forwards_text(&session.remote_forwards_text),
            parse_dynamic_forwards_text(&session.dynamic_forwards_text),
        );
    }

    /// 将 `ProxyJump` 各跳解析为连接凭据(匹配已保存会话名/主机，或 `user@host:port`)。
    fn resolve_proxy_jump_hops(&self, session: &SessionConfig) -> Result<Vec<JumpHop>, String> {
        let resolver = SecretResolver::new(self.app_settings.vault.clone());
        crate::core::ssh_build::resolve_proxy_jump_hops(session, &self.session_manager, &resolver)
    }

    fn session_keepalive_params(&self, session: &SessionConfig) -> (bool, u32, u8) {
        if !session.keepalive_enabled {
            return (false, 0, session.keepalive_count_max.max(1));
        }
        let count = session.keepalive_count_max.max(1);
        if session.keepalive_interval_secs > 0 {
            return (true, session.keepalive_interval_secs, count);
        }
        if self.default_keepalive_enabled && self.default_keepalive_interval_secs > 0 {
            return (
                true,
                self.default_keepalive_interval_secs,
                self.default_keepalive_count_max.max(1),
            );
        }
        (false, 0, count)
    }

    fn ensure_tab_log_writer(&mut self, tab_idx: usize) {
        if !self.session_log_enabled {
            return;
        }
        let settings = self.session_log_settings.clone();
        let Some(tab) = self.tabs.get_mut(tab_idx) else {
            return;
        };
        for pane in &mut tab.panes {
            if pane.log_writer.is_some() {
                continue;
            }
            let sid = pane.session_id.clone();
            let (name, host_line) = self
                .session_manager
                .get_session(&sid)
                .map(|s| {
                    (
                        s.name.clone(),
                        format!("{}@{}:{}", s.username, s.host, s.port),
                    )
                })
                .unwrap_or_else(|| (pane.title.clone(), String::new()));
            let mut writer = SessionLogWriter::new(sid, name, host_line, settings.clone());
            writer.write_connected();
            pane.log_writer = Some(writer);
        }
    }

    fn tab_auto_reconnect_enabled(&self, session_id: &str) -> bool {
        // 本机终端不入侧栏会话，也不走 SSH 自动重连。
        if crate::core::session::is_local_session_id(session_id) {
            return false;
        }
        self.session_manager
            .get_session(session_id)
            .map(|s| s.keepalive_auto_reconnect)
            .unwrap_or(self.auto_reconnect_enabled)
    }

    /// #201：对单个标签做前台激活重连判定（方案 §3）。
    /// 命中则复用现有重连管线（不清屏、不丢缓冲）；静默，不弹 Toast。
    fn try_foreground_reconnect_tab(&mut self, ctx: &egui::Context, idx: usize) {
        if !self.app_settings.reconnect_on_foreground {
            return;
        }
        if idx >= self.tabs.len() {
            return;
        }
        // 先取标量（不可变借用），再进可变区，避免借用冲突。
        // #201 复审：读粘性「本断线为意外」标记，不抢退避用的一次性信号；
        // 不再强依赖 tab_auto_reconnect_enabled（允许「仅回前台重连」场景）。
        let (unexpected, banner_shown, attempts) = {
            let Some(pane) = self.tabs[idx].active_pane_mut() else {
                return;
            };
            (
                pane.terminal.last_disconnect_was_unexpected(),
                pane.terminal.shows_persistent_disconnect_banner(),
                pane.ssh_auto_reconnect_attempts,
            )
        };
        let should = crate::core::reconnect::should_reconnect_on_activation(
            self.app_settings.reconnect_on_foreground,
            unexpected,
            banner_shown,
            attempts,
            crate::core::reconnect::DEFAULT_MAX_RECONNECT_ATTEMPTS,
        );
        if should {
            log::info!("#201 foreground activation: auto-reconnecting tab {idx}");
            // 回前台跳过剩余退避立刻连：先清排程再走现有管线（复审建议）。
            if let Some(pane) = self.tabs[idx].active_pane_mut() {
                pane.ssh_auto_reconnect_next = None;
            }
            // 复用现有管线；不清屏、不丢滚动缓冲（#177 已保证回同一现场）。
            self.reconnect_tab_at_inner(ctx, idx, /*reset_attempt_budget=*/ false);
        }
    }

    /// 焦点/遮挡边沿：画面从不可见回到可见时立刻重绘（替代「每秒硬醒」当主路径）。
    fn poll_viewport_visibility_repaint(&mut self, ctx: &egui::Context) {
        let (focused, occluded) = ctx.input(|i| {
            let v = i.viewport();
            (
                i.focused || v.focused.unwrap_or(false),
                v.occluded.unwrap_or(false),
            )
        });
        let focus_rose = focused && !self.prev_viewport_focused;
        let uncover = self.prev_viewport_occluded && !occluded;
        self.prev_viewport_focused = focused;
        self.prev_viewport_occluded = occluded;
        if focus_rose || uncover {
            ctx.request_repaint();
        }
    }

    /// #201：窗口焦点回归（focused false→true 边沿）扫全表 + 消费标签切换待检项。
    ///
    /// 须在同帧 `poll_viewport_visibility_repaint` **之前**调用，才能读到上一帧的
    /// `prev_viewport_focused`；visibility 末尾会把 prev 写成当前值。
    fn poll_foreground_reconnect(&mut self, ctx: &egui::Context) {
        if !self.app_settings.reconnect_on_foreground {
            self.pending_foreground_reconnect = None;
            return;
        }
        // 触发点 B：标签切换记录的待检项（复审阻塞 1：必须消费）。
        if let Some(idx) = self.pending_foreground_reconnect.take() {
            self.try_foreground_reconnect_tab(ctx, idx);
        }
        // 触发点 A：focused false→true 边沿扫全表（prev 由 visibility 轮询在帧末更新）。
        let focused = ctx.input(|i| i.focused);
        let rose = focused && !self.prev_viewport_focused;
        if !rose {
            return;
        }
        let idxs: Vec<usize> = (0..self.tabs.len()).collect();
        for idx in idxs {
            self.try_foreground_reconnect_tab(ctx, idx);
        }
    }

    fn poll_command_history_from_active_tab(&mut self) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let (sid, sname, cmd) = {
            let Some(tab) = self.tabs.get_mut(idx) else {
                return;
            };
            let Some(pane) = tab.active_pane_mut() else {
                return;
            };
            let cmd = pane.terminal.take_submitted_line();
            let sid = pane.session_id.clone();
            let sname = self
                .session_manager
                .get_session(&sid)
                .map(|s| s.name.clone());
            (sid, sname, cmd)
        };
        if let Some(command) = cmd {
            let preview = command_preview(&command, 120);
            let detail = serde_json::json!({
                "preview": preview,
                "len": command.len(),
            });
            self.audit_logger.record(
                AuditEvent::new(
                    AuditCategory::Command,
                    "command.submit",
                    AuditOutcome::Success,
                )
                .with_session(&sid)
                .with_detail(detail.clone()),
            );
            self.audit_logger.record(
                AuditEvent::new(AuditCategory::Command, "shell.exec", AuditOutcome::Success)
                    .with_session(&sid)
                    .with_detail(detail),
            );
            self.command_history
                .record(&command, Some(&sid), sname.as_deref(), true);
            // 不再在「敲命令」后自动弹「保存为片段」：
            // - 成功路径「刚好第 5 次」对用户像随机打扰；
            // - 失败路径曾用终端末尾是否像报错来猜，成功命令也会被旧报错误伤。
            // 入库改为：命令拦截 Toast 上的「保存为片段」，或片段分析里主动添加。
        }
    }

    fn flush_deferred_candidate_toast(&mut self, ctx: &egui::Context) {
        let Some(cand) = self.deferred_candidate_toast.take() else {
            return;
        };
        if self.active_toast.is_some() {
            // 有其它 Toast 时先挂起，下帧再试
            self.deferred_candidate_toast = Some(cand);
            return;
        }
        self.offer_fragment_candidate_toast(ctx, cand);
    }

    fn poll_session_log_commands(&mut self) {
        if !self.session_log_enabled {
            return;
        }
        let tab_count = self.tabs.len();
        for i in 0..tab_count {
            self.ensure_tab_log_writer(i);
        }
        for tab in &mut self.tabs {
            for pane in tab.panes.iter_mut() {
                if let Some(writer) = pane.log_writer.as_mut() {
                    while let Some(command) = pane.terminal.take_pending_log_command() {
                        writer.write_prompt_marker(&command);
                    }
                }
            }
        }
    }

    fn append_terminal_output_logs(&mut self) {
        if !self.session_log_enabled {
            return;
        }
        for tab in &mut self.tabs {
            for pane in tab.panes.iter_mut() {
                if let Some(writer) = pane.log_writer.as_mut() {
                    while let Some(chunk) = pane.terminal.take_pending_log_output() {
                        writer.append_output(&chunk);
                    }
                }
            }
        }
    }

    fn flush_session_log_buffers_for_session(&mut self, session_id: &str) {
        if !self.session_log_enabled {
            return;
        }
        for tab in &mut self.tabs {
            for pane in tab.panes.iter_mut() {
                if pane.session_id == session_id {
                    if let Some(writer) = pane.log_writer.as_mut() {
                        writer.flush_pending_output();
                    }
                }
            }
        }
    }

    fn id_sidebar_connection_search() -> egui::Id {
        egui::Id::unique("mistterm_sidebar_connection_search")
    }

    fn id_fragment_panel_search() -> egui::Id {
        egui::Id::unique("mistterm_fragment_panel_search")
    }

    /// 存在模态/表单/查找条等需使用标准编辑快捷键(⌘C/V/A)的 UI
    fn global_shortcuts_blocked(&self) -> bool {
        self.dialog_flags.new_session
            || self.dialog_flags.edit_session
            || self.dialog_flags.about
            || self.crash_notice.is_some()
            || self.dialog_flags.licenses
            || self.update_ui.dialog_open()
            || self.dialog_flags.preferences
            || self.fragment_state.show_fragments_dialog
            || self.fragment_state.show_fragment_vars_dialog
            || self.fragment_state.show_fragment_analytics_dialog
            || self.dialog_flags.audit_timeline
            || self.dialog_flags.agent_install
            || self.dialog_flags.ask_knowledge
            || self.fragment_state.variable_dialog.open
            || self.fragment_state.fragment_library.open
            || self.fragment_state.send_sequence_dialog.open
            || self.rule_manager_dialog.open
            || self.terminal_search.open
            || self.delete_session_confirm.is_some()
            || self.close_tab_confirm_idx.is_some()
            || self.pending_tab_rename.is_some()
            || self.cmd_audit_confirm.is_some()
            || self.ai_danger_confirm.is_some()
            || self.batch_exec_dialog.open
            || self.fragment_state.quick_selector.open
            || self.fragment_state.command_palette.open
            || self.large_upload_pending_path.is_some()
            || self.ssh_import_dialog.open
            || self.foreign_import_dialog.open
            || self.command_history_overlay.open
            || self.fragment_state.paste_history_overlay.open
            || self.session_log_dialog.open
            || self.team_members_dialog.open
            || self.help_docs_dialog.open
            || self.dialog_flags.ai_settings
            || self.fragment_state.team_fragment_versions.open
            || self.fragment_state.team_fragment_shares.open
            || self.team_settings_dialog.open
            || self.dialog_flags.open_existing_connection
    }

    /// 右侧 dock 都是终端的辅助面板；只打开/查看时不应让终端失去键盘。
    fn auxiliary_dock_open(&self) -> bool {
        self.fragment_state.show_fragment_panel
            || self.show_monitor_panel
            || self.show_ai_panel
            || self.show_sftp_panel
            || self.show_port_forward_panel
            || self.credential_panel.open
            || self.cloud_sync_panel.open
    }

    /// 是否将键盘输入交给 PTY。
    ///
    /// 辅助 dock 打开时，只有 dock 内 TextEdit/表单真正持有键盘焦点才阻止 PTY；
    /// 普通查看、滚动、点按钮后，活动终端仍然是默认输入目标。
    fn should_capture_pty_keyboard(&self, ctx: &egui::Context) -> bool {
        if self.global_shortcuts_blocked() {
            return false;
        }
        // AI 草稿在 Foreground(Central 之后)：用 memory 实时查焦点，避免晚一帧。
        let ai_draft_focused = self.show_ai_panel
            && (self.ai_panel.is_draft_input_focused()
                || ctx.memory(|m| m.has_focus(egui::Id::unique("mistterm_ai_draft"))));
        if ai_draft_focused {
            return false;
        }
        // 任何 UI TextEdit/IME 优先于「终端仍想要键盘」。
        // 半角 `,` 是广播式 Event::Text；全角 `，` 走 IME Composition，只进当前 IME 目标。
        // 若仍按 terminal_wants 抢键，全角标点会进终端 ime_capture 并被清空。
        if ctx.egui_wants_keyboard_input() && !self.active_terminal_has_keyboard_focus() {
            return false;
        }
        let terminal_focused = self
            .active_tab
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.active_terminal())
            .map(|term| term.is_terminal_focused() || term.wants_terminal_keyboard())
            .unwrap_or(false);
        if terminal_focused {
            return true;
        }
        if self.auxiliary_dock_open() {
            return true;
        }
        false
    }

    /// AI/表单持有输入时，释放终端 wants + IME 焦点，让全角/半角都进当前 TextEdit。
    fn release_terminal_keyboard_if_ui_typing(&mut self, ctx: &egui::Context) {
        let ai_draft_focused = self.show_ai_panel
            && (self.ai_panel.is_draft_input_focused()
                || ctx.memory(|m| m.has_focus(egui::Id::unique("mistterm_ai_draft"))));
        let ui_typing =
            ai_draft_focused || (ctx.egui_wants_keyboard_input() && !self.active_terminal_has_keyboard_focus());
        if !ui_typing {
            return;
        }
        for tab in &mut self.tabs {
            for pane in tab.panes_mut() {
                pane.terminal.release_keyboard_for_ui_input(ctx);
            }
        }
    }

    /// 编辑菜单 Copy/Paste/Select All 是否作用于当前终端标签(含 egui 菜单打开时)。
    fn edit_menu_targets_active_terminal(&self, _ctx: &egui::Context) -> bool {
        if self.global_shortcuts_blocked() {
            return false;
        }
        if self.auxiliary_dock_open()
            && self.show_ai_panel
            && self.ai_panel.is_draft_input_focused()
        {
            return false;
        }
        self.active_tab
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.active_terminal())
            .is_some()
    }

    /// 终端复制快捷键路由：PTY 聚焦时，或菜单全选后 PTY 失焦但选区仍在时。
    fn route_terminal_copy_shortcut(&self, ctx: &egui::Context) -> bool {
        if self.global_shortcuts_blocked() {
            return false;
        }
        if self.route_edit_shortcuts_to_terminal(ctx) {
            return true;
        }
        if self.auxiliary_dock_open()
            && self.show_ai_panel
            && self.ai_panel.is_draft_input_focused()
        {
            return false;
        }
        if ctx.egui_wants_keyboard_input() {
            return false;
        }
        self.active_tab
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.active_terminal())
            .map(|t| t.has_active_selection())
            .unwrap_or(false)
    }

    /// 编辑菜单 ⌘C/⌘V/全选 是否应发给远端 PTY(否则发给当前焦点控件)
    fn route_edit_shortcuts_to_terminal(&self, ctx: &egui::Context) -> bool {
        if self.global_shortcuts_blocked() {
            return false;
        }
        let ai_draft_focused = self.show_ai_panel
            && (self.ai_panel.is_draft_input_focused()
                || ctx.memory(|m| m.has_focus(egui::Id::unique("mistterm_ai_draft"))));
        if ai_draft_focused {
            return false;
        }
        if ctx.egui_wants_keyboard_input() && !self.active_terminal_has_keyboard_focus() {
            return false;
        }
        let terminal_focused = self
            .active_tab
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.active_terminal())
            .map(|term| term.is_terminal_focused() || term.wants_terminal_keyboard())
            .unwrap_or(false);
        if terminal_focused {
            return true;
        }
        if self.auxiliary_dock_open() {
            return true;
        }
        // 菜单栏/弹层操作后 PTY 可能短暂失焦，但当前标签仍是终端时应继续路由复制/粘贴/全选。
        self.active_tab
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.active_terminal())
            .is_some()
    }

    /// 将剪贴板内容粘贴到当前获得焦点的 egui 控件(如弹窗内 TextEdit)
    pub(crate) fn menu_paste_to_focused_widget(&self, ctx: &egui::Context) {
        if let Ok(mut clip) = arboard::Clipboard::new() {
            if let Ok(text) = clip.get_text() {
                if !text.is_empty() {
                    ctx.input_mut(|i| i.events.push(egui::Event::Paste(text)));
                    ctx.request_repaint();
                }
            }
        }
    }

    pub(crate) fn menu_paste_for_context(&mut self, ctx: &egui::Context) {
        if self.edit_menu_targets_active_terminal(ctx) {
            self.menu_paste_to_terminal(ctx);
        } else {
            self.menu_paste_to_focused_widget(ctx);
        }
    }

    pub(crate) fn menu_copy_for_context(&mut self, ctx: &egui::Context) {
        if self.edit_menu_targets_active_terminal(ctx) {
            self.menu_copy_terminal(ctx);
        } else {
            ctx.input_mut(|i| i.events.push(egui::Event::Copy));
            ctx.request_repaint();
        }
    }

    pub(crate) fn menu_select_all_for_context(&mut self, ctx: &egui::Context) {
        if self.edit_menu_targets_active_terminal(ctx) {
            self.menu_select_all_terminal(ctx);
        }
        // 表单内全选无标准 Event，依赖 ⌘A；菜单项在表单场景下不重复发终端全选
    }

    fn focus_sidebar_connection_search(&mut self, ctx: &egui::Context) {
        if self.sidebar_collapsed {
            self.sidebar_collapsed = false;
            self.sidebar_user_dismissed_responsive = false;
        }
        // 交出终端键盘/IME，否则下一帧 Ctrl+J 后的字符仍进 PTY（表现为会话名当命令）。
        for tab in &mut self.tabs {
            for pane in tab.panes_mut() {
                pane.terminal.release_keyboard_for_ui_input(ctx);
            }
        }
        ctx.memory_mut(|m| m.request_focus(Self::id_sidebar_connection_search()));
        let j = crate::platform::accel("J");
        self.notify_auto(match crate::i18n::language(ctx) {
            crate::i18n::UiLanguage::En => format!("Focused connection search ({j})"),
            crate::i18n::UiLanguage::Zh => format!("已聚焦连接搜索框({})", j),
        });
    }

    fn open_command_palette(&mut self, ctx: &egui::Context) {
        for tab in &mut self.tabs {
            for pane in tab.panes_mut() {
                pane.terminal.release_keyboard_for_ui_input(ctx);
            }
        }
        self.fragment_state.command_palette.open_fresh();
        ctx.memory_mut(|m| {
            m.request_focus(crate::ui::command_palette::CommandPalette::search_id())
        });
    }

    fn focus_active_terminal(&mut self) {
        if let Some(term) = self.current_terminal_mut() {
            term.request_keyboard_focus();
        }
    }

    /// 命令面板画在工作区最后，打开时 [`global_shortcuts_blocked`] 为真，终端不再收键。
    fn show_command_palette(&mut self, ctx: &egui::Context, theme: &crate::ui::theme::Theme) {
        if !self.fragment_state.command_palette.open {
            return;
        }
        let items = self.command_palette_items(ctx);
        match self.fragment_state.command_palette.show(ctx, theme, &items) {
            crate::ui::command_palette::PaletteOutcome::Idle => {}
            crate::ui::command_palette::PaletteOutcome::Close => {
                self.fragment_state.command_palette.open = false;
            }
            crate::ui::command_palette::PaletteOutcome::Run(id) => {
                self.fragment_state.command_palette.open = false;
                self.run_command_palette(ctx, id);
            }
        }
    }

    fn command_palette_items(
        &self,
        ctx: &egui::Context,
    ) -> Vec<crate::ui::command_palette::PaletteItem> {
        use crate::ui::command_palette::{
            session_launch, PaletteId, PaletteItem, PaletteKind, SessionLaunch,
        };
        let mut items = Vec::new();
        let open_ids: std::collections::HashSet<String> = self
            .tabs
            .iter()
            .map(|t| t.primary_session_id())
            .collect();
        for session in self.session_manager.list_sessions() {
            let detail = match session_launch(open_ids.contains(&session.id)) {
                SessionLaunch::FocusOpenTab => {
                    crate::i18n::tr(ctx, "Focus open tab", "聚焦已打开的标签")
                }
                SessionLaunch::Connect => crate::i18n::tr(ctx, "Connect", "连接"),
            };
            let target = if session.username.is_empty() {
                format!("{}:{}", session.host, session.port)
            } else {
                format!("{}@{}:{}", session.username, session.host, session.port)
            };
            items.push(PaletteItem {
                id: PaletteId::Session(session.id.clone()),
                kind: PaletteKind::Session,
                title: session.name.clone(),
                detail: detail.to_string(),
                search: format!(
                    "{} {} {} {} {}",
                    session.name, session.host, session.username, session.group, target
                ),
            });
        }
        for fragment in self.fragment_state.fragment_manager.list() {
            let title = crate::i18n::fragment_display_title(ctx, fragment);
            let tags = fragment.tags.join(" ");
            items.push(PaletteItem {
                id: PaletteId::Snippet(fragment.id.clone()),
                kind: PaletteKind::Snippet,
                title: command_preview(&title, 64),
                detail: crate::i18n::tr(ctx, "Run snippet", "执行片段").to_string(),
                search: format!(
                    "{} {} {} {} {} {} {}",
                    title,
                    fragment.title,
                    fragment.title_en.as_deref().unwrap_or(""),
                    fragment.command,
                    fragment.category,
                    fragment.category_en.as_deref().unwrap_or(""),
                    tags
                ),
            });
        }
        for seq in self.fragment_state.send_sequences.list() {
            let preview = crate::core::sequence_lines(&seq.body)
                .into_iter()
                .find(|line| !line.is_empty())
                .unwrap_or_default();
            items.push(PaletteItem {
                id: PaletteId::Sequence(seq.id.clone()),
                kind: PaletteKind::Sequence,
                title: command_preview(&seq.name, 64),
                detail: crate::i18n::tr(ctx, "Send in this session", "发到当前会话").to_string(),
                search: format!(
                    "{} {} 发送序列 send sequence macro 宏 {}",
                    seq.name, preview, seq.body
                ),
            });
        }
        let mut seen_cmd = std::collections::HashSet::new();
        let mut kept = 0usize;
        for entry in self.command_history.entries_newest_first() {
            if kept >= 200 {
                break;
            }
            if !seen_cmd.insert(entry.command.clone()) {
                continue;
            }
            kept += 1;
            let session_name = entry.session_name.clone().unwrap_or_default();
            items.push(PaletteItem {
                id: PaletteId::History(entry.command.clone()),
                kind: PaletteKind::History,
                title: command_preview(&entry.command, 72),
                detail: crate::i18n::tr(ctx, "Fill terminal", "填入终端").to_string(),
                search: format!("{} {session_name}", entry.command),
            });
        }
        Self::push_palette_actions(ctx, &mut items);
        items
    }

    fn push_palette_actions(
        ctx: &egui::Context,
        items: &mut Vec<crate::ui::command_palette::PaletteItem>,
    ) {
        use crate::ui::command_palette::{PaletteAction, PaletteId, PaletteItem, PaletteKind};
        let mut add = |action: PaletteAction,
                       title_en: &'static str,
                       title_zh: &'static str,
                       detail_en: &'static str,
                       detail_zh: &'static str,
                       keywords: &str| {
            let title = crate::i18n::tr(ctx, title_en, title_zh);
            let detail = crate::i18n::tr(ctx, detail_en, detail_zh);
            items.push(PaletteItem {
                id: PaletteId::Action(action),
                kind: PaletteKind::Action,
                title: title.to_string(),
                detail: detail.to_string(),
                search: format!("{title_en} {title_zh} {detail_en} {detail_zh} {keywords} {title}"),
            });
        };
        add(
            PaletteAction::NewSession,
            "New session",
            "新建会话",
            "New connection",
            "新建连接",
            "profile",
        );
        add(
            PaletteAction::NewTab,
            "New terminal tab",
            "新建终端标签",
            "Duplicate Tab",
            "复制标签",
            "tab",
        );
        add(
            PaletteAction::LocalShell,
            "Local shell",
            "本机终端",
            "This computer",
            "本机",
            "local",
        );
        add(
            PaletteAction::Sftp,
            "Files",
            "文件",
            "Open files",
            "打开文件",
            "files 文件 SFTP",
        );
        add(
            PaletteAction::Monitor,
            "Monitor",
            "监控",
            "CPU and memory",
            "CPU 与内存",
            "cpu memory",
        );
        add(
            PaletteAction::Ai,
            "AI assistant",
            "AI 助手",
            "Open AI panel",
            "打开 AI 面板",
            "ai",
        );
        add(
            PaletteAction::PortForward,
            "Port forwarding",
            "端口转发",
            "Tunnels",
            "隧道",
            "forward socks tunnel",
        );
        add(
            PaletteAction::Preferences,
            "Preferences",
            "偏好设置",
            "Settings",
            "设置",
            "settings",
        );
        add(
            PaletteAction::CommandHistory,
            "Command history window",
            "命令历史窗口",
            "Open history",
            "打开历史",
            "history",
        );
        add(
            PaletteAction::SnippetLibrary,
            "Snippet library",
            "命令片段库",
            "Edit snippets",
            "编辑片段",
            "fragment library",
        );
        add(
            PaletteAction::SnippetPanel,
            "Snippets panel",
            "片段面板",
            "Open snippets",
            "打开片段",
            "fragment",
        );
        add(
            PaletteAction::QuickSnippets,
            "Quick Snippets",
            "快速片段",
            "Pick a snippet",
            "选择片段",
            "picker",
        );
        add(
            PaletteAction::FindInTerminal,
            "Find in terminal",
            "终端内查找",
            "Search output",
            "搜索输出",
            "find search",
        );
        add(
            PaletteAction::About,
            "About MistTerm",
            "关于 MistTerm",
            "Shortcuts",
            "快捷键",
            "about help",
        );
        add(
            PaletteAction::Immersive,
            "Immersive mode",
            "沉浸式模式",
            "Hide the activity rail",
            "隐藏活动栏",
            "rail",
        );
        add(
            PaletteAction::Credentials,
            "Credentials",
            "凭证",
            "Saved secrets",
            "已存凭证",
            "vault password",
        );
        add(
            PaletteAction::CloudSync,
            "Cloud sync",
            "云同步",
            "Sync this device",
            "同步这台设备",
            "sync",
        );
        add(
            PaletteAction::Disconnect,
            "Disconnect",
            "断开连接",
            "Keep the output",
            "保留输出",
            "disconnect",
        );
        add(
            PaletteAction::Reconnect,
            "Reconnect",
            "重新连接",
            "Connect again",
            "再次连接",
            "reconnect",
        );
        add(
            PaletteAction::BatchExec,
            "Batch execute",
            "批量执行",
            "Run on many hosts",
            "在多台主机上执行",
            "batch",
        );
        add(
            PaletteAction::SendSequences,
            "Send sequences",
            "发送序列",
            "Named lines for this session",
            "当前会话的按行发送",
            "macro 宏 sequence",
        );
        add(
            PaletteAction::RuleManager,
            "Automation Rules",
            "自动化规则",
            "Output trigger patterns",
            "输出触发规则",
            "trigger regex toast 正则",
        );
    }

    fn run_command_palette(
        &mut self,
        ctx: &egui::Context,
        id: crate::ui::command_palette::PaletteId,
    ) {
        use crate::ui::command_palette::PaletteId;
        match id {
            PaletteId::Session(sid) => {
                self.select_session(ctx, &sid);
                self.focus_active_terminal();
            }
            PaletteId::Snippet(fid) => {
                if let Some(frag) = self.fragment_state.fragment_manager.get(&fid).cloned() {
                    // 与快速片段选择器相同：直接执行；有变量则先填写。
                    self.execute_fragment(ctx, &frag);
                } else {
                    self.notify_auto(crate::i18n::tr(
                        ctx,
                        "Snippet no longer exists",
                        "找不到该片段",
                    ));
                }
            }
            PaletteId::Sequence(id) => self.start_send_sequence(ctx, &id),
            PaletteId::History(cmd) => self.palette_fill_history(ctx, &cmd),
            PaletteId::Action(action) => self.run_palette_action(ctx, action),
        }
    }

    /// 历史命令只填进输入行，不代按回车。
    fn palette_fill_history(&mut self, ctx: &egui::Context, command: &str) {
        let Some(idx) = self.active_tab else {
            self.notify_auto(crate::i18n::tr(
                ctx,
                "Open a terminal tab first",
                "请先打开终端标签",
            ));
            return;
        };
        let connected = self
            .tabs
            .get(idx)
            .and_then(|t| t.active_terminal())
            .is_some_and(|t| t.is_connected());
        if !connected {
            self.notify_auto(crate::i18n::tr(
                ctx,
                "Connect to a terminal first, then the command can be filled in",
                "请先连接终端，再把历史命令填进去",
            ));
            return;
        }
        if self.insert_audited_command_at(ctx, idx, command) == CommandSendResult::Sent {
            self.notify_auto(inserted_command_status_message(ctx, command));
            self.focus_active_terminal();
        }
    }

    fn run_palette_action(
        &mut self,
        ctx: &egui::Context,
        action: crate::ui::command_palette::PaletteAction,
    ) {
        use crate::ui::command_palette::PaletteAction;
        match action {
            PaletteAction::NewSession => self.dialog_flags.new_session = true,
            PaletteAction::NewTab => self.open_new_tab_from_selection(ctx),
            PaletteAction::LocalShell => self.open_local_shell_tab(ctx),
            PaletteAction::Sftp => self.toggle_sftp_panel(ctx),
            PaletteAction::Monitor => self.toggle_monitor_panel(ctx),
            PaletteAction::Ai => self.toggle_ai_panel(ctx),
            PaletteAction::PortForward => self.toggle_port_forward_panel(ctx),
            PaletteAction::Preferences => self.open_preferences_dialog(),
            PaletteAction::CommandHistory => self.menu_open_command_history(ctx),
            PaletteAction::SnippetLibrary => self.open_snippet_library_dialog(),
            PaletteAction::SnippetPanel => self.toggle_fragment_sidebar(ctx),
            PaletteAction::QuickSnippets => self.fragment_state.quick_selector.open = true,
            PaletteAction::FindInTerminal => self.toggle_terminal_search(),
            PaletteAction::About => self.dialog_flags.about = true,
            PaletteAction::Immersive => self.toggle_activity_rail(),
            PaletteAction::Credentials => {
                if self.ensure_right_dock_allowed_or_warn(ctx) {
                    self.open_right_dock_panel(ActiveRightDock::Credential);
                }
            }
            PaletteAction::CloudSync => {
                self.open_cloud_sync_panel(ctx);
            }
            PaletteAction::Disconnect => self.disconnect_ssh_keep_buffer_active(ctx),
            PaletteAction::Reconnect => self.reconnect_active_tab(ctx),
            PaletteAction::BatchExec => self.menu_open_batch_exec(ctx),
            PaletteAction::SendSequences => {
                self.fragment_state.send_sequence_dialog.open_manager(&self.fragment_state.send_sequences);
            }
            PaletteAction::RuleManager => {
                self.open_rule_manager_dialog();
            }
        }
    }

    fn switch_tab_to_index(&mut self, idx: usize) {
        if idx < self.tabs.len() {
            let switched_to_different = self.active_tab != Some(idx);
            self.active_tab = Some(idx);
            self.selected_session_id = Some(self.tabs[idx].primary_session_id());
            // #93：聚焦即清除标签注意提示。
            self.tabs[idx].clear_attention();
            // #201 触发点 B：切到的标签若处于意外断线态，主循环里按偏好尝试前台重连
            // （此处无 ctx，只记候选，poll_foreground_reconnect 统一处理）。
            if switched_to_different {
                self.pending_foreground_reconnect = Some(idx);
            }
            // 点击标签标题（含已活动标签）激活后，键盘应立即可用：
            // 同帧标签条先渲染、终端后渲染，any_click 会把 terminal_wants_keyboard
            // 清掉，但 request_keyboard_focus 同时置 pending_focus_terminal，
            // 终端绘制时在 any_click 清除之后消费 pending，焦点得以保留。
            // 仅作用于活动 pane（pending 是 per-terminal 字段，非活动窗格不受影响）。
            if self.tabs[idx].active_terminal().is_some() {
                self.focus_active_terminal();
            }
        }
    }

    fn switch_to_next_tab(&mut self) {
        if self.tabs.len() <= 1 {
            return;
        }
        let cur = match self.active_tab {
            Some(i) if i < self.tabs.len() => i,
            _ => 0,
        };
        let next = (cur + 1) % self.tabs.len();
        self.switch_tab_to_index(next);
    }

    fn switch_to_prev_tab(&mut self) {
        if self.tabs.len() <= 1 {
            return;
        }
        let cur = match self.active_tab {
            Some(i) if i < self.tabs.len() => i,
            _ => 0,
        };
        let prev = if cur == 0 {
            self.tabs.len() - 1
        } else {
            cur - 1
        };
        self.switch_tab_to_index(prev);
    }

    /// 移除标签前先断开 SSH(FUNCTIONAL_SPEC §1.3.4)
    fn remove_tab_at(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs[idx].stop_all_logs();
        self.tabs[idx].disconnect_all_panes();
        self.tabs.remove(idx);
        if let Some(active) = self.active_tab {
            if active == idx {
                self.active_tab = self.tabs.len().checked_sub(1);
            } else if active > idx {
                self.active_tab = Some(active - 1);
            }
        }
        self.selected_session_id = self
            .active_tab
            .and_then(|i| self.tabs.get(i))
            .map(|t| t.primary_session_id());
    }

    fn request_close_tab_at(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let need_confirm = self.tabs[idx].any_connected_or_connecting();
        if need_confirm {
            self.close_tab_confirm_idx = Some(idx);
        } else {
            self.remove_tab_at(idx);
        }
    }

    fn request_close_active_tab(&mut self) {
        let Some(idx) = self.active_tab else {
            return;
        };
        self.request_close_tab_at(idx);
    }

    /// FUNCTIONAL_SPEC §1.3.5：断开 SSH，标签与屏幕缓冲保留(不可再输入)
    fn disconnect_ssh_keep_buffer_at(&mut self, ctx: &egui::Context, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) else {
            return;
        };
        if let Some(w) = pane.log_writer.as_mut() {
            w.stop_log();
        }
        let sid = pane.session_id.clone();
        let host = self
            .session_manager
            .get_session(&sid)
            .map(|s| s.host.clone())
            .unwrap_or_default();
        pane.terminal.disconnect_ssh_keep_buffer();
        self.sync_monitor_panel_to_active_tab();
        self.audit_logger.record(
            AuditEvent::new(
                AuditCategory::Session,
                "session.disconnect",
                AuditOutcome::Success,
            )
            .with_session(&sid)
            .with_host(&host),
        );
        self.notify_auto(
            crate::i18n::tr(
                ctx,
                "SSH disconnected on this tab (output kept; reconnect or close)",
                "已断开连接（本标签输出已保留，可重新连接或关闭标签）",
            )
            .to_string(),
        );
    }

    fn disconnect_ssh_keep_buffer_active(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.active_tab else {
            self.notify_auto(
                crate::i18n::tr(ctx, "Open a terminal tab first", "请先打开终端标签").to_string(),
            );
            return;
        };
        self.disconnect_ssh_keep_buffer_at(ctx, idx);
    }

    fn reconnect_tab_at(&mut self, ctx: &egui::Context, idx: usize) {
        self.reconnect_tab_at_inner(ctx, idx, true);
    }

    /// `reset_attempt_budget`：手动重连清掉自动重连次数。自动退避触发时保留次数，成功连上后再清。
    fn reconnect_tab_at_inner(
        &mut self,
        ctx: &egui::Context,
        idx: usize,
        reset_attempt_budget: bool,
    ) {
        if idx >= self.tabs.len() {
            return;
        }
        let was_local = self
            .tabs
            .get(idx)
            .and_then(|t| t.active_terminal())
            .is_some_and(|t| t.is_local_shell());
        if was_local {
            crate::local_shell::set_repaint_context(ctx);
            // #392：重连会换掉 TerminalView，未发出的启动 `cd` 须跟着搬走，否则失败重试丢继承目录。
            let pending_cwd = self
                .tabs
                .get(idx)
                .and_then(|t| t.active_terminal())
                .and_then(|t| t.pending_startup_directory())
                .map(|s| s.to_string());
            let mut terminal = self.new_terminal_view();
            if let Err(e) = terminal.connect_local_shell() {
                self.notify_error(match crate::i18n::language(ctx) {
                    crate::i18n::UiLanguage::En => format!("Failed to reopen local shell: {e}"),
                    crate::i18n::UiLanguage::Zh => format!("无法重新打开本机终端：{e}"),
                });
                return;
            }
            let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) else {
                return;
            };
            pane.ssh_auto_reconnect_next = None;
            if reset_attempt_budget {
                pane.ssh_auto_reconnect_attempts = 0;
            }
            pane.session_id = format!(
                "{}{}",
                crate::core::session::LOCAL_SESSION_ID_PREFIX,
                terminal.ssh_session_id().unwrap_or(0)
            );
            pane.terminal = terminal;
            pane.ssh_temp_key = None;
            if let Some(cwd) = pending_cwd.as_deref() {
                pane.terminal.arm_startup_directory(cwd);
            }
            self.notify_auto(
                crate::i18n::tr(ctx, "Reconnecting local shell…", "正在重新打开本机终端…")
                    .to_string(),
            );
            ctx.request_repaint();
            return;
        }
        let (sid, offline, pending_cwd) = {
            let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) else {
                return;
            };
            pane.ssh_auto_reconnect_next = None;
            if reset_attempt_budget {
                pane.ssh_auto_reconnect_attempts = 0;
            }
            let sid = pane.session_id.clone();
            let offline = pane.terminal.offline_input_snapshot();
            // #392：首连失败后「重试」会走到这里，未发出的启动 `cd` 必须带进新 TerminalView。
            let pending_cwd = pane
                .terminal
                .pending_startup_directory()
                .map(|s| s.to_string());
            pane.terminal.disconnect();
            (sid, offline, pending_cwd)
        };
        let Some(session) = self.session_manager.get_session(&sid).cloned() else {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "No session profile found; cannot reconnect",
                    "未找到会话配置，无法重连",
                )
                .to_string(),
            );
            return;
        };
        let mut temp_key = None;
        let mut terminal = self.new_terminal_view();
        self.terminal_connect_session(ctx, &mut terminal, &session, &mut temp_key);
        let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) else {
            return;
        };
        pane.terminal = terminal;
        pane.ssh_temp_key = temp_key;
        if let Some(cwd) = pending_cwd.as_deref() {
            pane.terminal.arm_startup_directory(cwd);
        }
        pane.terminal
            .restore_offline_input_snapshot(offline.0, offline.1);
        pane.title =
            crate::core::session_tab_label_with(&session, self.app_settings.tab_label_show_host);
        self.session_manager.mark_session_connected(&sid);
        if self.show_monitor_panel {
            self.sync_monitor_panel_to_active_tab();
        }
        self.notify_auto(format!(
            "{} {}",
            crate::i18n::tr(ctx, "Reconnecting:", "正在重连："),
            session.name
        ));
    }

    fn reconnect_active_tab(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.active_tab else {
            self.notify_auto(
                crate::i18n::tr(ctx, "Open a terminal tab first", "请先打开终端标签").to_string(),
            );
            return;
        };
        self.reconnect_tab_at(ctx, idx);
    }

    /// 活动标签：SCP 直传或弹出 ≥10MB 选择(与拖放共用，FUNCTIONAL_SPEC §4.3)
    fn enqueue_upload_for_active_tab(&mut self, ctx: &egui::Context, path: std::path::PathBuf) {
        use crate::core::{decide_upload_dispatch, format_bytes_short, UploadDispatch};

        if self.current_terminal().is_some_and(|t| t.is_local_shell()) {
            self.notify_warn(crate::i18n::tr(
                ctx,
                "File transfer needs an SSH session — local shell tabs are unsupported.",
                "文件传输需要 SSH 会话，本机终端标签不支持。",
            ));
            return;
        }

        match decide_upload_dispatch(path.as_path(), self.active_tab.is_some()) {
            UploadDispatch::NoActiveTab => {
                self.notify_auto(
                    crate::i18n::tr(
                        ctx,
                        "Open a terminal tab first to upload",
                        "请先打开终端标签后再上传",
                    )
                    .to_string(),
                );
            }
            UploadDispatch::PromptLargeFile { size_bytes } => {
                let disp = path.display().to_string();
                self.large_upload_pending_path = Some(path);
                self.notify_auto(match crate::i18n::language(ctx) {
                    crate::i18n::UiLanguage::En => format!(
                        "Large file (≥10 MB); choose upload method: {} ({})",
                        disp,
                        format_bytes_short(size_bytes)
                    ),
                    crate::i18n::UiLanguage::Zh => format!(
                        "文件较大(≥10 MB)，请选择上传方式：{}({})",
                        disp,
                        format_bytes_short(size_bytes)
                    ),
                });
            }
            UploadDispatch::ScpDirect { size_bytes } => {
                if let Some(terminal) = self.current_terminal_mut() {
                    match terminal.start_upload(path.as_path()) {
                        Ok(_) => {
                            self.notify_auto(format!(
                                "{} {}({})",
                                crate::i18n::tr(ctx, "Starting SCP upload:", "开始 SCP 上传："),
                                path.display(),
                                format_bytes_short(size_bytes)
                            ));
                        }
                        Err(e) => {
                            self.notify_error(format!(
                                "{} {}",
                                crate::i18n::tr(ctx, "Upload failed:", "上传失败："),
                                e
                            ));
                        }
                    }
                }
            }
        }
    }

    fn modal_header(
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
        title: &str,
        should_close: &mut bool,
    ) {
        if crate::ui::chrome::modal_header(
            ui,
            theme,
            title,
            crate::ui::chrome::modal_title_font_size(theme),
        ) {
            *should_close = true;
        }
    }

    /// 弹窗标题行(标题 + 右上角 ×)。与 [`Self::modal_header`] 相同。
    fn modal_header_title_only(
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
        title: &str,
        should_close: &mut bool,
    ) {
        Self::modal_header(ui, theme, title, should_close);
    }

    /// 居中模态窗打开时不绘制右 dock Foreground，避免与弹窗标题栏 × 叠在同一位置。
    /// 偏好设置等视口居中弹窗不抑制：弹窗在终端区，不与右侧 dock 关闭钮重叠。
    fn suppress_right_dock_foreground(&self) -> bool {
        self.dialog_flags.new_session
            || self.dialog_flags.edit_session
            || self.fragment_state.show_fragments_dialog
            || self.fragment_state.show_fragment_vars_dialog
            || self.dialog_flags.ai_settings
            || self.fragment_state.variable_dialog.open
            || self.ssh_import_dialog.open
            || self.foreign_import_dialog.open
            || self.delete_session_confirm.is_some()
            || self.close_tab_confirm_idx.is_some()
            || self.pending_tab_rename.is_some()
            || self.cmd_audit_confirm.is_some()
            || self.ai_danger_confirm.is_some()
            || self.batch_exec_dialog.open
            || self.fragment_state.send_sequence_dialog.open
            || self.rule_manager_dialog.open
            || self.fragment_state.quick_selector.open
            || self.fragment_state.command_palette.open
            || self.fragment_state.team_fragment_editor.open
            || self.fragment_state.team_fragment_conflict.is_some()
    }

    /// 合并 `<占位符>` 替换与 `{{ … }}` 得到「填写片段变量」弹窗中的初值。
    fn sync_pending_fragment_command_edit(&mut self) {
        let session = self
            .selected_session_id
            .as_deref()
            .and_then(|sid| self.session_manager.get_session(sid));
        let m: HashMap<String, String> = self.fragment_state.pending_fragment_vars.iter().cloned().collect();
        self.fragment_state.pending_fragment_command_edit =
            expand_fragment_command_stages(&self.fragment_state.pending_fragment_command, session, &m)
                .unwrap_or_else(|_| self.fragment_state.pending_fragment_command.clone());
    }

    fn build_fragment_command_preview(
        &self,
        fragment: &FragmentStats,
        values: &HashMap<String, String>,
    ) -> String {
        let session = self.session_for_selected();
        crate::core::build_fragment_command_preview(fragment, session, values)
    }

    fn finalize_fragment_command_text(
        &self,
        text: &str,
        values: &HashMap<String, String>,
    ) -> Result<String, String> {
        let session = self.session_for_selected();
        crate::core::finalize_fragment_command_text(text, session, values)
    }

    fn session_for_selected(&self) -> Option<&crate::core::SessionConfig> {
        self.selected_session_id
            .as_deref()
            .and_then(|sid| self.session_manager.get_session(sid))
    }

    fn finalize_pending_fragment_send(&self) -> Result<String, String> {
        let m: HashMap<String, String> = self.fragment_state.pending_fragment_vars.iter().cloned().collect();
        self.finalize_fragment_command_text(&self.fragment_state.pending_fragment_command_edit, &m)
    }

    fn current_terminal_mut(&mut self) -> Option<&mut TerminalView> {
        let idx = self.active_tab?;
        self.tabs.get_mut(idx)?.active_terminal_mut()
    }

    fn current_terminal(&self) -> Option<&TerminalView> {
        let idx = self.active_tab?;
        self.tabs.get(idx)?.active_terminal()
    }

    /// 监控侧栏跟随当前标签：重新绑定 SSH 会话上的 exec。
    ///
    /// #251：面板关闭后若已初始化，仍保持后台采集（系统通知 / 角标）；
    /// 从未打开过且未初始化时不主动开采集。
    pub(crate) fn sync_monitor_panel_to_active_tab(&mut self) {
        if !self.show_monitor_panel && !self.monitor_panel.is_initialized() {
            return;
        }
        let Some(tab) = self.active_tab.and_then(|i| self.tabs.get(i)) else {
            self.monitor_panel.clear();
            return;
        };
        if let Some(term) = tab.active_terminal() {
            if term.is_connected() {
                if let (Some(h), Some(mgr)) = (term.ssh_session_handle(), term.ssh_manager_clone())
                {
                    self.monitor_panel.init(h, mgr);
                    return;
                }
            }
        }
        self.monitor_panel.clear();
    }

    /// macOS ⌘ 与 Windows/Linux Ctrl(FUNCTIONAL_SPEC §7)
    #[inline]
    fn input_primary_mod(i: &egui::InputState) -> bool {
        crate::ui::keyboard_shortcuts::input_primary_mod(i)
    }

    fn active_terminal_has_keyboard_focus(&self) -> bool {
        self.active_tab
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.active_terminal())
            .map(|term| term.is_terminal_focused())
            .unwrap_or(false)
    }

    /// 终端持有键盘焦点时，MistTerm 全局快捷键一律不抢占(Ctrl/⌘ 组合交给 PTY / readline)。
    fn app_shortcut_overrides_terminal(&self, _i: &egui::InputState) -> bool {
        !self.active_terminal_has_keyboard_focus()
    }

    /// 标签/分屏导航(spec §6.2)：终端聚焦时仍由 MistTerm 处理。
    fn app_tab_navigation_enabled(&self) -> bool {
        self.app_global_shortcuts_enabled()
    }

    fn app_global_shortcuts_enabled(&self) -> bool {
        !self.global_shortcuts_blocked()
    }

    /// 为给定会话配置追加一个新终端标签并发起连接(不检查是否已有同会话标签)
    fn apply_team_vault_from_sync(&mut self) {
        let Some(tid) = self.team_service.state.current_team_id.clone() else {
            return;
        };
        let Some(entry) = self.team_service.state.sync_entry_for(&tid).cloned() else {
            return;
        };
        match apply_vault_for_team(&mut self.app_settings.vault, &entry) {
            Ok(()) => {
                let _ = self.app_settings.save();
                self.audit_logger.record(
                    AuditEvent::new(
                        AuditCategory::Config,
                        "config.vault_apply",
                        AuditOutcome::Success,
                    )
                    .with_detail(serde_json::json!({ "team_id": tid })),
                );
            }
            Err(e) => {
                self.team_service.state.last_error = e.clone();
                let _ = self.team_service.state.save();
                self.notify_error(e);
            }
        }
    }

    fn connect_team_server(&mut self, ctx: &egui::Context, server_key: &str) {
        let Some(server) = self
            .team_service
            .current_team_servers()
            .into_iter()
            .find(|s| s.list_key() == server_key)
        else {
            return;
        };
        let team_id = self
            .team_service
            .state
            .current_team_id
            .clone()
            .unwrap_or_default();
        let mut session = SessionConfig::default();
        session.name = server.name.clone();
        session.host = server.host.clone();
        session.port = server.port;
        session.username = server.username.clone();
        session.group = crate::i18n::tr(ctx, "Team", "团队").to_string();
        if !server.vault_credential_path.is_empty() {
            if let Some((mount, path, field)) = parse_vault_credential_path(
                &server.vault_credential_path,
                &self.app_settings.vault.default_mount,
            ) {
                session.secret_backend = SecretBackend::VaultKv {
                    mount,
                    path,
                    field,
                    version: None,
                };
                self.audit_logger.record(
                    AuditEvent::new(
                        AuditCategory::Vault,
                        "config.vault_read",
                        AuditOutcome::Success,
                    )
                    .with_resource(&server.vault_credential_path)
                    .with_detail(serde_json::json!({
                        "team_id": team_id,
                        "server_id": server.id,
                    })),
                );
            }
        }
        self.audit_logger.record(
            AuditEvent::new(
                AuditCategory::Session,
                "shell.connect",
                AuditOutcome::Success,
            )
            .with_host(&server.host)
            .with_detail(serde_json::json!({
                "team_id": team_id,
                "server_id": server.id,
                "port": server.port,
            })),
        );
        self.push_tab_connecting(ctx, &session);
    }

    fn push_tab_connecting(&mut self, ctx: &egui::Context, session: &SessionConfig) {
        let mut terminal = self.new_terminal_view();
        let mut temp_key = None;
        self.terminal_connect_session(ctx, &mut terminal, session, &mut temp_key);
        let title = self.next_tab_title_for_session(session);
        let inherited_cd = self.pending_new_tab_cwd.take();
        // #392 复审：复用 TerminalView::arm_startup_directory——等 shell 提示符
        // 就绪才发 `cd -- '…'`（避免打进 MOTD/banner 输出流），与分屏继承同机制。
        //
        // #401 第 4 条：换会话继承时，源窗格和目标连接未必是同一台机器/同一个账号，
        // 所以带上源窗格探到的远端身份，让新连接连上、探到自己的身份后再决定发不发。
        // 源标签就是这条会话时不用比——目录本来就是它自己的。
        let source = self
            .active_tab
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.panes.get(t.active_pane));
        let same_session = source.map(|p| p.session_id == session.id).unwrap_or(false);
        let origin = if same_session {
            None
        } else {
            source.and_then(|p| p.terminal.remote_identity())
        };
        if let Some(cwd) = inherited_cd.as_deref() {
            if same_session {
                terminal.arm_startup_directory(cwd);
            } else {
                terminal.arm_startup_directory_cross_session(cwd, origin);
            }
        }
        self.tabs.push(TerminalTab::single(TerminalPane::new(
            session.id.clone(),
            title,
            terminal,
        )));
        if let Some(tab) = self.tabs.last_mut() {
            tab.panes[0].ssh_temp_key = temp_key;
            // OSC 侧目录缓存同步给 terminal，双通道保持一致（复审软注）。
            if let Some(cwd) = inherited_cd.as_deref() {
                tab.panes[0].shell_cwd = Some(cwd.to_string());
            }
        }
        let idx = self.tabs.len() - 1;
        self.ensure_tab_log_writer(idx);
        self.active_tab = Some(idx);
        self.session_manager.mark_session_connected(&session.id);
    }

    /// 标签标题：`名称 · host`；同一会话多开时追加 `#2`。
    fn next_tab_title_for_session(&self, session: &SessionConfig) -> String {
        let base =
            crate::core::session_tab_label_with(session, self.app_settings.tab_label_show_host);
        let dup = self
            .tabs
            .iter()
            .filter(|t| t.primary_session_id() == session.id)
            .count();
        if dup == 0 {
            base
        } else {
            format!("{} #{}", base, dup + 1)
        }
    }

    fn menu_open_batch_exec(&mut self, ctx: &egui::Context) {
        let mut preselect = Vec::new();
        for tab in &self.tabs {
            for pane in &tab.panes {
                if pane.terminal.is_connected() {
                    preselect.push(pane.session_id.clone());
                }
            }
        }
        self.batch_exec_dialog.open(&preselect);
        ctx.request_repaint();
    }

    fn build_batch_targets(&self, ctx: &egui::Context, include_team: bool) -> Vec<BatchTarget> {
        let mut out = Vec::new();
        for s in self.session_manager.list_sessions() {
            out.push(BatchTarget {
                id: s.id.clone(),
                label: format!("{} · {}", s.name, s.host),
                group: if s.group.is_empty() {
                    crate::i18n::tr(ctx, "Default", "默认").to_string()
                } else {
                    s.group.clone()
                },
            });
        }
        if include_team {
            for srv in self.team_service.current_team_servers() {
                out.push(BatchTarget {
                    id: format!("{TEAM_TARGET_PREFIX}{}", srv.list_key()),
                    label: format!("{} · {}", srv.name, srv.host),
                    group: crate::i18n::tr(ctx, "Team", "团队").to_string(),
                });
            }
        }
        out
    }

    /// Agent「全部主机」：本地会话优先，再补团队服务器；按 `user@host:port` 去重，避免同机跑两次。
    fn build_agent_batch_targets(&self, ctx: &egui::Context) -> Vec<BatchTarget> {
        use crate::core::push_unique_batch_target;
        use std::collections::HashSet;

        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for s in self.session_manager.list_sessions() {
            push_unique_batch_target(
                &mut out,
                &mut seen,
                &s.host,
                s.port,
                &s.username,
                BatchTarget {
                    id: s.id.clone(),
                    label: format!("{} · {}", s.name, s.host),
                    group: if s.group.is_empty() {
                        crate::i18n::tr(ctx, "Default", "默认").to_string()
                    } else {
                        s.group.clone()
                    },
                },
            );
        }
        for srv in self.team_service.current_team_servers() {
            push_unique_batch_target(
                &mut out,
                &mut seen,
                &srv.host,
                srv.port,
                &srv.username,
                BatchTarget {
                    id: format!("{TEAM_TARGET_PREFIX}{}", srv.list_key()),
                    label: format!("{} · {}", srv.name, srv.host),
                    group: crate::i18n::tr(ctx, "Team", "团队").to_string(),
                },
            );
        }
        out
    }

    fn team_server_to_session(
        &self,
        ctx: &egui::Context,
        server: &crate::core::team::TeamServer,
    ) -> SessionConfig {
        let mut session = SessionConfig::default();
        session.name = server.name.clone();
        session.host = server.host.clone();
        session.port = server.port;
        session.username = server.username.clone();
        session.group = crate::i18n::tr(ctx, "Team", "团队").to_string();
        if !server.vault_credential_path.is_empty() {
            if let Some((mount, path, field)) = parse_vault_credential_path(
                &server.vault_credential_path,
                &self.app_settings.vault.default_mount,
            ) {
                session.secret_backend = SecretBackend::VaultKv {
                    mount,
                    path,
                    field,
                    version: None,
                };
            }
        }
        session
    }

    fn session_to_ssh_config(&self, session: &SessionConfig) -> Result<SshConfig, String> {
        let resolver = SecretResolver::new(self.app_settings.vault.clone());
        let resolved = resolver
            .resolve_session(session)
            .map_err(|e| e.to_string())?;
        let jump_hops = self.resolve_proxy_jump_hops(session)?;
        let (ka_on, ka_int, ka_max) = self.session_keepalive_params(session);
        Ok(crate::core::ssh_build::build_ssh_config(
            session,
            resolved.password,
            resolved.private_key_path,
            jump_hops,
            ka_on,
            ka_int,
            ka_max,
        ))
    }

    fn batch_exec_allowed(&mut self, ctx: &egui::Context, command: &str) -> bool {
        let audit = self.local_audit_for_send(command);
        match audit.action {
            CmdAuditAction::Block => {
                self.record_cmd_audit_event(
                    "command.blocked",
                    command,
                    &audit,
                    AuditOutcome::Denied,
                );
                self.notify_error_titled(
                    crate::i18n::tr(
                        ctx,
                        "Local check: command blocked",
                        "本地检查：该命令被禁止",
                    ),
                    command_preview(command, 80),
                );
                false
            }
            CmdAuditAction::Confirm => {
                self.notify_warn_titled(
                    crate::i18n::tr(ctx, "Batch run blocked", "无法批量执行"),
                    crate::i18n::tr(
                        ctx,
                        "Command requires confirmation in an interactive terminal.",
                        "该命令需在交互终端中二次确认。",
                    ),
                );
                false
            }
            CmdAuditAction::Alert => {
                self.record_cmd_audit_event(
                    "command.alert",
                    command,
                    &audit,
                    AuditOutcome::Success,
                );
                true
            }
            CmdAuditAction::Allow => true,
        }
    }

    fn start_batch_exec(&mut self, ctx: &egui::Context) {
        let command = self.batch_exec_dialog.command.trim().to_string();
        if command.is_empty() || self.batch_exec_dialog.selected.is_empty() {
            return;
        }
        if !self.batch_exec_allowed(ctx, &command) {
            return;
        }
        let parallel = self.batch_exec_dialog.max_parallel as usize;
        let selected: Vec<String> = self.batch_exec_dialog.selected.iter().cloned().collect();
        let mut jobs = Vec::new();
        for id in selected {
            if let Some(key) = id.strip_prefix(TEAM_TARGET_PREFIX) {
                let Some(server) = self
                    .team_service
                    .current_team_servers()
                    .into_iter()
                    .find(|s| s.list_key() == key)
                else {
                    continue;
                };
                let session = self.team_server_to_session(ctx, &server);
                let label = format!("{} · {}", server.name, server.host);
                match self.session_to_ssh_config(&session) {
                    Ok(config) => jobs.push(BatchExecJob {
                        target_id: id,
                        label,
                        config,
                    }),
                    Err(e) => {
                        self.notify_auto(format!(
                            "{} {}: {}",
                            crate::i18n::tr(ctx, "Credential error for", "凭据错误："),
                            label,
                            e
                        ));
                        return;
                    }
                }
            } else if let Some(session) = self.session_manager.get_session(&id) {
                let label = format!("{} · {}", session.name, session.host);
                match self.session_to_ssh_config(session) {
                    Ok(config) => jobs.push(BatchExecJob {
                        target_id: id,
                        label,
                        config,
                    }),
                    Err(e) => {
                        self.notify_auto(format!(
                            "{} {}: {}",
                            crate::i18n::tr(ctx, "Credential error for", "凭据错误："),
                            label,
                            e
                        ));
                        return;
                    }
                }
            }
        }
        if jobs.is_empty() {
            return;
        }
        self.audit_logger.record(
            AuditEvent::new(AuditCategory::Session, "batch.exec", AuditOutcome::Success)
                .with_detail(serde_json::json!({
                    "hosts": jobs.len(),
                    "command_preview": command_preview(&command, 120),
                })),
        );
        self.batch_exec_dialog.running = true;
        self.batch_exec_dialog.results.clear();
        let (tx, rx) = std::sync::mpsc::channel();
        self.batch_exec_rx = Some(rx);
        std::thread::spawn(move || {
            let rows = run_batch_parallel(jobs, command, parallel);
            let _ = tx.send(rows);
        });
        ctx.request_repaint();
    }

    fn record_fragment_execution(&mut self, fragment_id: &str, success: bool, dur_ms: u64) {
        let ts = chrono::Utc::now().timestamp();
        let (scope, team_id) = if self.team_service.find_team_fragment(fragment_id).is_some() {
            (
                "team".to_string(),
                self.team_service.state.current_team_id.clone(),
            )
        } else {
            ("personal".to_string(), None)
        };
        let user = self.team_service.state.user.as_ref();
        let display_name = user.map(|u| {
            if !u.display_name.is_empty() {
                u.display_name.clone()
            } else if !u.username.is_empty() {
                u.username.clone()
            } else {
                u.email.clone()
            }
        });
        self.fragment_state.fragment_usage_log
            .append(crate::core::FragmentUsageEvent {
                ts,
                fragment_id: fragment_id.to_string(),
                scope,
                team_id: team_id.clone(),
                user_id: user.map(|u| u.id.clone()),
                display_name,
                success,
                duration_ms: dur_ms,
            });
        let _ = self.fragment_state.fragment_usage_log.save_if_dirty();

        if self.fragment_state.fragment_manager.get_by_id(fragment_id).is_some() {
            self.fragment_state.fragment_manager
                .record_execution(fragment_id, success, dur_ms);
            let _ = self
                .fragment_state.fragment_manager
                .save(&FragmentManager::default_config_path());
        } else if self.team_service.find_team_fragment(fragment_id).is_some() {
            self.team_service
                .record_fragment_usage(fragment_id, success, dur_ms);
            if let Some(tid) = team_id {
                self.team_service
                    .spawn_report_fragment_usage(&tid, fragment_id, success, dur_ms);
            }
        }
    }

    fn market_item_for_stats(&self, frag: &FragmentStats) -> Option<crate::core::MarketFragment> {
        let id = frag.tags.iter().find_map(|t| t.strip_prefix("mkt:"))?;
        self.fragment_state.market_catalog
            .fragments()
            .iter()
            .find(|f| f.id == id)
            .cloned()
    }

    fn poll_market_catalog_refresh(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.fragment_state.market_catalog_refresh_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(state) => {
                self.fragment_state.market_catalog = state;
                self.fragment_state.market_catalog_refresh_rx = None;
                self.fragment_state.market_catalog_refresh_pending = false;
                ctx.request_repaint();
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.fragment_state.market_catalog_refresh_rx = None;
                self.fragment_state.market_catalog_refresh_pending = false;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    fn start_market_catalog_refresh(&mut self) {
        if self.fragment_state.market_catalog_refresh_rx.is_some() {
            return;
        }
        let api_base = self.app_settings.team.normalized_api_base();
        let token = self.team_service.current_access_token();
        let query = crate::core::MarketCatalogQuery {
            category: self.fragment_state.fragment_filter_category.clone(),
            search: self.fragment_state.fragment_search_query.clone(),
            limit: 200,
            cursor: String::new(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.fragment_state.market_catalog_refresh_rx = Some(rx);
        self.fragment_state.market_catalog_refresh_pending = true;
        let mut state = self.fragment_state.market_catalog.clone();
        std::thread::spawn(move || {
            state.refresh_blocking(&api_base, token.as_deref(), &query);
            let _ = tx.send(state);
        });
    }

    fn start_market_catalog_load_more(&mut self) {
        if self.fragment_state.market_catalog_refresh_rx.is_some() || !self.fragment_state.market_catalog.has_more() {
            return;
        }
        let api_base = self.app_settings.team.normalized_api_base();
        let token = self.team_service.current_access_token();
        let query = crate::core::MarketCatalogQuery {
            category: self.fragment_state.fragment_filter_category.clone(),
            search: self.fragment_state.fragment_search_query.clone(),
            limit: 200,
            cursor: self.fragment_state.market_catalog.cache.cursor.clone(),
        };
        let (tx, rx) = std::sync::mpsc::channel();
        self.fragment_state.market_catalog_refresh_rx = Some(rx);
        let mut state = self.fragment_state.market_catalog.clone();
        std::thread::spawn(move || {
            state.load_more_blocking(&api_base, token.as_deref(), &query);
            let _ = tx.send(state);
        });
    }

    fn install_market_fragment(&mut self, ctx: &egui::Context, item: &crate::core::MarketFragment) {
        let api_base = self.app_settings.team.normalized_api_base();
        let token = self.team_service.current_access_token();
        match crate::core::install_into_personal_library(&mut self.fragment_state.fragment_manager, item) {
            Ok(()) => {
                self.fragment_state.market_catalog
                    .report_install_blocking(&api_base, token.as_deref(), &item.id);
                let _ = self
                    .fragment_state.fragment_manager
                    .save(&FragmentManager::default_config_path());
                self.notify_auto(format!(
                    "{} {}",
                    crate::i18n::tr(ctx, "Added to personal library:", "已添加到个人库："),
                    item.title
                ));
            }
            Err(e) if e == "already_installed" => {
                self.notify_auto(
                    crate::i18n::tr(
                        ctx,
                        "This market snippet is already in your library",
                        "该市场片段已在个人库中",
                    )
                    .to_string(),
                );
            }
            Err(e) => {
                self.notify_auto(format!(
                    "{} {}",
                    crate::i18n::tr(ctx, "Install failed:", "安装失败："),
                    e
                ));
            }
        }
    }

    fn refresh_fragment_analytics_dashboard(&mut self) {
        let personal: Vec<_> = self.fragment_state.fragment_manager.get_all().to_vec();
        self.fragment_state.fragment_analytics_snapshot = self.team_service.build_fragment_analytics_dashboard(
            &personal,
            self.fragment_state.fragment_analytics_range,
            &self.fragment_state.fragment_usage_log,
        );
        let cutoff = self.fragment_state.fragment_analytics_range.cutoff_unix();
        self.fragment_state.fragment_recommendations =
            crate::core::recommend_from_history(&self.command_history, &personal, cutoff, 8);
    }

    fn export_efficiency_report(&mut self, ctx: &egui::Context) {
        let md = crate::core::build_efficiency_report_markdown(
            &self.fragment_state.fragment_analytics_snapshot,
            self.fragment_state.fragment_analytics_range,
            &self.fragment_state.fragment_recommendations,
        );
        if let Ok(mut clip) = arboard::Clipboard::new() {
            if clip.set_text(&md).is_ok() {
                self.notify_auto(
                    crate::i18n::tr(
                        ctx,
                        "Efficiency report (Markdown) copied to clipboard",
                        "效率报告(Markdown)已复制到剪贴板",
                    )
                    .to_string(),
                );
                return;
            }
        }
        self.notify_auto(
            crate::i18n::tr(ctx, "Failed to copy efficiency report", "复制效率报告失败")
                .to_string(),
        );
    }

    fn export_efficiency_report_pdf(&mut self, ctx: &egui::Context) {
        let pdf = match crate::core::build_efficiency_report_pdf(
            &self.fragment_state.fragment_analytics_snapshot,
            self.fragment_state.fragment_analytics_range,
            &self.fragment_state.fragment_recommendations,
        ) {
            Ok(bytes) => bytes,
            Err(e) => {
                self.notify_auto(format!(
                    "{} {}",
                    crate::i18n::tr(ctx, "PDF export failed:", "PDF 导出失败："),
                    e
                ));
                return;
            }
        };
        let default_name = format!(
            "mistterm-efficiency-{}.pdf",
            chrono::Local::now().format("%Y%m%d")
        );
        let Some(path) = crate::ui::file_dialog::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("PDF", &["pdf"])
            .save_file()
        else {
            return;
        };
        match std::fs::write(&path, pdf) {
            Ok(()) => {
                self.notify_auto(format!(
                    "{} {}",
                    crate::i18n::tr(ctx, "Efficiency report saved:", "效率报告已保存："),
                    path.display()
                ));
            }
            Err(e) => {
                self.notify_auto(format!(
                    "{} {}",
                    crate::i18n::tr(ctx, "Failed to write PDF:", "写入 PDF 失败："),
                    e
                ));
            }
        }
    }

    fn add_fragment_from_recommendation(&mut self, ctx: &egui::Context, index: usize) {
        let Some(rec) = self.fragment_state.fragment_recommendations.get(index).cloned() else {
            return;
        };
        let cand = candidate_from_success_recommendation(&rec);
        self.offer_fragment_candidate_toast(ctx, cand);
    }

    fn open_fragment_analytics_dialog(&mut self) {
        if self.team_service.is_logged_in() && self.team_service.team_members.is_empty() {
            self.team_service.spawn_list_team_members();
        }
        self.refresh_fragment_analytics_dashboard();
        self.fragment_state.show_fragment_analytics_dialog = true;
    }

    fn export_fragment_analytics_json(&mut self, ctx: &egui::Context) {
        let json = match crate::core::export_dashboard_json(
            &self.fragment_state.fragment_analytics_snapshot,
            self.fragment_state.fragment_analytics_range,
        ) {
            Ok(j) => j,
            Err(e) => {
                self.notify_auto(format!(
                    "{}: {e}",
                    crate::i18n::tr(ctx, "Export failed", "导出失败")
                ));
                return;
            }
        };
        let default_name = format!(
            "mistterm-analytics-{}.json",
            chrono::Local::now().format("%Y%m%d")
        );
        if let Some(path) = crate::ui::file_dialog::FileDialog::new()
            .set_file_name(&default_name)
            .add_filter("JSON", &["json"])
            .save_file()
        {
            match std::fs::write(&path, &json) {
                Ok(()) => {
                    self.notify_auto(format!(
                        "{} {}",
                        crate::i18n::tr(ctx, "Analytics JSON saved:", "分析 JSON 已保存："),
                        path.display()
                    ));
                    return;
                }
                Err(e) => {
                    self.notify_auto(format!(
                        "{} {e}",
                        crate::i18n::tr(ctx, "Save failed:", "保存失败：")
                    ));
                    return;
                }
            }
        }
        if let Ok(mut clip) = arboard::Clipboard::new() {
            if clip.set_text(&json).is_ok() {
                self.notify_auto(
                    crate::i18n::tr(
                        ctx,
                        "Analytics JSON copied to clipboard",
                        "分析 JSON 已复制到剪贴板",
                    )
                    .to_string(),
                );
                return;
            }
        }
        self.notify_auto(
            crate::i18n::tr(ctx, "Failed to export analytics JSON", "导出分析 JSON 失败")
                .to_string(),
        );
    }

    fn schedule_market_catalog_debounce(&mut self) {
        if self.fragment_state.fragment_list_scope != FragmentListScope::Market {
            return;
        }
        self.fragment_state.market_catalog_debounce_deadline =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(450));
    }

    fn poll_market_catalog_debounce(&mut self) {
        let Some(deadline) = self.fragment_state.market_catalog_debounce_deadline else {
            return;
        };
        if std::time::Instant::now() < deadline {
            return;
        }
        self.fragment_state.market_catalog_debounce_deadline = None;
        if self.fragment_state.fragment_list_scope == FragmentListScope::Market {
            self.start_market_catalog_refresh();
        }
    }

    fn sync_market_catalog_query_fingerprint(&mut self) {
        if self.fragment_state.fragment_list_scope != FragmentListScope::Market {
            return;
        }
        let fp = (
            self.fragment_state.fragment_filter_category.clone(),
            self.fragment_state.fragment_search_query.clone(),
        );
        if fp != self.fragment_state.market_catalog_query_fingerprint {
            self.fragment_state.market_catalog_query_fingerprint = fp;
            self.schedule_market_catalog_debounce();
        }
    }

    fn split_tab_at(&mut self, ctx: &egui::Context, idx: usize, layout: TabLayout) {
        if idx >= self.tabs.len() || !self.tabs[idx].can_split() {
            return;
        }
        let active = self.tabs[idx]
            .active_pane
            .min(self.tabs[idx].panes.len().saturating_sub(1));
        // 先用缓存 cwd 建窗；源会话带外刷新异步完成后由 poll_inherit_cwd_deliveries 补投递。
        let inherit_cwd = self.refresh_source_cwd_for_inherit(ctx, idx, active);
        if self.tabs[idx].panes[active].terminal.is_local_shell() {
            crate::local_shell::set_repaint_context(ctx);
            let mut terminal = self.new_terminal_view();
            if let Err(e) = terminal.connect_local_shell_in(inherit_cwd.as_deref()) {
                self.notify_error(match crate::i18n::language(ctx) {
                    crate::i18n::UiLanguage::En => format!("Failed to split local shell: {e}"),
                    crate::i18n::UiLanguage::Zh => format!("本机终端分屏失败：{e}"),
                });
                return;
            }
            let session_id = format!(
                "{}{}",
                crate::core::session::LOCAL_SESSION_ID_PREFIX,
                terminal.ssh_session_id().unwrap_or(0)
            );
            let n = self.tabs[idx].panes.len() + 1;
            let title2 = format!(
                "{} ({n})",
                crate::i18n::tr(ctx, "Local Shell", "本机终端")
            );
            let pane2 = TerminalPane::new(session_id, title2, terminal);
            let tab = &mut self.tabs[idx];
            tab.add_pane_with_layout(pane2, layout);
            self.ensure_tab_log_writer(idx);
            self.notify_auto(crate::i18n::tr(ctx, "Split terminal pane", "已分屏").to_string());
            return;
        }
        let session_id = self.tabs[idx].panes[active].session_id.clone();
        let Some(session) = self.session_manager.get_session(&session_id).cloned() else {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "This tab has no saved session, so it cannot split.",
                    "这个标签没有对应的已保存会话，没法分屏。",
                )
                .to_string(),
            );
            return;
        };
        let mut terminal = self.new_terminal_view();
        let mut temp_key = None;
        self.terminal_connect_session(ctx, &mut terminal, &session, &mut temp_key);
        if let Some(cwd) = inherit_cwd.as_deref() {
            terminal.arm_startup_directory(cwd);
        }
        let n = self.tabs[idx].panes.len() + 1;
        let title2 = format!(
            "{} ({n})",
            crate::core::session_tab_label_with(&session, self.app_settings.tab_label_show_host)
        );
        let mut pane2 = TerminalPane::new(session.id.clone(), title2, terminal);
        pane2.ssh_temp_key = temp_key;
        let tab = &mut self.tabs[idx];
        tab.add_pane_with_layout(pane2, layout);
        let dest_pane = tab.panes.len().saturating_sub(1);
        self.track_inherit_cwd_delivery(idx, active, idx, dest_pane);
        self.ensure_tab_log_writer(idx);
        self.notify_auto(crate::i18n::tr(ctx, "Split terminal pane", "已分屏").to_string());
    }

    fn merge_active_split(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let Some(tab) = self.tabs.get_mut(idx) else {
            return;
        };
        if !tab.is_split() {
            self.notify_auto(
                crate::i18n::tr(ctx, "This tab is not split", "当前没有分屏").to_string(),
            );
            return;
        }
        tab.unsplit_keep_active();
        self.notify_auto(crate::i18n::tr(ctx, "Merged split panes", "已合并分屏").to_string());
    }

    fn toggle_broadcast_input(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let Some(tab) = self.tabs.get_mut(idx) else {
            return;
        };
        if !tab.is_split() {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Split the tab before broadcasting input",
                    "先分屏，再开广播输入",
                )
                .to_string(),
            );
            return;
        }
        tab.broadcast_input = !tab.broadcast_input;
        let on = tab.broadcast_input;
        self.notify_auto(if on {
            crate::i18n::tr(
                ctx,
                "Broadcast on — keystrokes go to every pane",
                "广播输入已开，键入会发到每个窗格",
            )
            .to_string()
        } else {
            crate::i18n::tr(ctx, "Broadcast off", "广播输入已关").to_string()
        });
    }

    fn close_pane_tab_at(&mut self, ctx: &egui::Context, tab_idx: usize, pane_idx: usize) {
        if tab_idx >= self.tabs.len() {
            return;
        }
        if self.tabs[tab_idx].close_pane(pane_idx) {
            self.notify_auto(
                crate::i18n::tr(ctx, "Closed terminal pane", "已关闭该窗格").to_string(),
            );
        }
    }

    fn maybe_collapse_narrow_split(
        &mut self,
        ctx: &egui::Context,
        tab_idx: usize,
        column_w: f32,
    ) {
        if column_w >= crate::ui::tab_pane::NARROW_SPLIT_COLLAPSE_W {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(tab_idx) {
            if tab.is_split() {
                tab.unsplit_keep_active();
                self.notify_auto(
                    crate::i18n::tr(
                        ctx,
                        "The window is too narrow, so the split was merged.",
                        "窗口太窄，分屏已合并。",
                    )
                    .to_string(),
                );
            }
        }
    }

    fn unsplit_tab_at(&mut self, ctx: &egui::Context, idx: usize) {
        if idx >= self.tabs.len() || !self.tabs[idx].is_split() {
            return;
        }
        self.tabs[idx].unsplit_keep_active();
        self.notify_auto(crate::i18n::tr(ctx, "Merged split panes", "已合并分屏").to_string());
    }

    /// ⌘T / Ctrl+T：为左侧当前选中会话新开标签；未选中时提示(与 ⌘N 新建配置区分)
    /// 一键打开本机终端标签（不写入侧栏 `sessions.json`）。
    /// #392：继承当前活动标签活动窗格的 OSC 7/9;9 cwd（与分屏 `split_tab_at` 同通道）。
    pub(crate) fn open_local_shell_tab(&mut self, ctx: &egui::Context) {
        let inherit = self
            .active_tab
            .and_then(|i| self.tab_pane_inherit_cwd(i));
        self.open_local_shell_tab_with_cwd(ctx, inherit);
    }

    /// #392：同 [`Self::open_local_shell_tab`]，可显式传入继承目录（复制标签用右键源 tab）。
    pub(crate) fn open_local_shell_tab_with_cwd(
        &mut self,
        ctx: &egui::Context,
        cwd: Option<String>,
    ) {
        crate::local_shell::set_repaint_context(ctx);
        let mut terminal = self.new_terminal_view();
        if let Err(e) = terminal.connect_local_shell_in(cwd.as_deref()) {
            self.notify_error(match crate::i18n::language(ctx) {
                crate::i18n::UiLanguage::En => format!("Failed to open local shell: {e}"),
                crate::i18n::UiLanguage::Zh => format!("无法打开本机终端：{e}"),
            });
            return;
        }
        let base = crate::i18n::tr(ctx, "Local Shell", "本机终端").to_string();
        let dup = self
            .tabs
            .iter()
            .filter(|t| t.panes.iter().any(|p| p.terminal.is_local_shell()))
            .count();
        let title = if dup == 0 {
            base
        } else {
            format!("{} #{}", base, dup + 1)
        };
        let session_id = format!(
            "{}{}",
            crate::core::session::LOCAL_SESSION_ID_PREFIX,
            terminal.ssh_session_id().unwrap_or(0)
        );
        let mut pane = TerminalPane::new(session_id, title, terminal);
        // connect_local_shell_in 已写入 terminal.shell_cwd；同步 pane 字段供后续继承。
        pane.shell_cwd = pane.terminal.shell_cwd().map(|s| s.to_string());
        self.tabs.push(TerminalTab::single(pane));
        let idx = self.tabs.len() - 1;
        self.ensure_tab_log_writer(idx);
        self.active_tab = Some(idx);
        ctx.request_repaint();
    }

    /// #392：取指定标签活动窗格的 shell cwd。
    /// #419 点查跟进：改为委托 [`Self::pane_inherit_cwd_at`]（统一继承源，A 方案）。
    /// 只读缓存，不发起刷新查询；复制标签/本机新标签不需要实时性，避免无谓 exec。
    pub(crate) fn tab_pane_inherit_cwd(&self, tab_idx: usize) -> Option<String> {
        let active = self.active_pane_idx(tab_idx)?;
        self.pane_inherit_cwd_at(tab_idx, active)
    }

    /// #419 点查跟进：取指定标签活动窗格的继承源目录。
    ///
    /// A 方案：所有继承入口（新标签 / 分屏 / 复制标签）统一走这里，
    /// 优先 `terminal.shell_cwd()`（OSC 7 / 手敲 cd / 带外查询都会更新），
    /// 否则退回 `pane.shell_cwd`，不再各处各读各的。
    fn pane_inherit_cwd_at(&self, tab_idx: usize, pane_idx: usize) -> Option<String> {
        let tab = self.tabs.get(tab_idx)?;
        let pane = tab.panes.get(pane_idx)?;
        pane.terminal
            .shell_cwd()
            .map(|s| s.to_string())
            .or_else(|| pane.shell_cwd.clone())
    }

    fn active_pane_idx(&self, tab_idx: usize) -> Option<usize> {
        let tab = self.tabs.get(tab_idx)?;
        Some(tab.active_pane.min(tab.panes.len().saturating_sub(1)))
    }

    /// 继承前对源会话发起带外 cwd 刷新；**立即**返回缓存目录，不阻塞 UI 线程。
    ///
    /// 调用方先用返回值 `arm_startup_directory` 建窗；再用
    /// [`Self::track_inherit_cwd_delivery`] 登记目标 pane，
    /// [`Self::poll_inherit_cwd_deliveries`] 在刷新完成后补发/更新启动 cd。
    fn refresh_source_cwd_for_inherit(
        &mut self,
        _ctx: &egui::Context,
        tab_idx: usize,
        pane_idx: usize,
    ) -> Option<String> {
        let fallback = self.pane_inherit_cwd_at(tab_idx, pane_idx);
        let Some(pane) = self.tabs.get_mut(tab_idx).and_then(|t| t.panes.get_mut(pane_idx))
        else {
            return fallback;
        };
        if pane.terminal.is_local_shell() {
            // 本机 shell 没有 /proc 通道（Windows/ConPTY），缓存就是实时的。
            return fallback;
        }
        pane.terminal.start_oob_cwd_refresh();
        fallback
    }

    /// 登记「源刷新完成后投递到目标 pane」。目标须已创建并（通常）已用缓存 cwd arm 过。
    fn track_inherit_cwd_delivery(
        &mut self,
        source_tab: usize,
        source_pane: usize,
        dest_tab: usize,
        dest_pane: usize,
    ) {
        let Some(src) = self.tabs.get(source_tab).and_then(|t| t.panes.get(source_pane)) else {
            return;
        };
        if src.terminal.is_local_shell() {
            return;
        }
        let Some(dest) = self.tabs.get(dest_tab).and_then(|t| t.panes.get(dest_pane)) else {
            return;
        };
        let same_session = src.session_id == dest.session_id;
        let origin = if same_session {
            None
        } else {
            src.terminal.remote_identity()
        };
        // 跨会话且源身份未知：初始 arm 已放弃；迟到刷新也不得发明继承。
        if !same_session && origin.is_none() {
            log::debug!("oob cwd inherit: skip track, cross-session source identity unknown");
            return;
        }
        self.pending_inherit_cwd.push(PendingInheritCwd {
            source_session_id: src.session_id.clone(),
            source_pane_token: src.pane_token,
            dest_session_id: dest.session_id.clone(),
            dest_pane_token: dest.pane_token,
            same_session,
            origin,
            started: Instant::now(),
        });
    }

    /// 轮询源会话带外刷新；完成后只更新目标「尚未发出」的启动 cd 路径，保留原 policy。
    fn poll_inherit_cwd_deliveries(&mut self, ctx: &egui::Context) {
        if self.pending_inherit_cwd.is_empty() {
            return;
        }
        let budget = Duration::from_millis(
            crate::terminal::oob_cwd::OOB_REFRESH_TIMEOUT_MS as u64 + 200,
        );
        let mut keep = Vec::with_capacity(self.pending_inherit_cwd.len());
        let mut need_repaint = false;
        for job in std::mem::take(&mut self.pending_inherit_cwd) {
            if Instant::now().saturating_duration_since(job.started) > budget {
                log::debug!(
                    "oob cwd inherit: abandon after {:?}, keep cached startup cd",
                    budget
                );
                continue;
            }
            let Some((src_ti, src_pi)) = crate::ui::tab_pane::pane_location_by_token(
                &self.tabs,
                &job.source_session_id,
                job.source_pane_token,
            ) else {
                log::debug!("oob cwd inherit: source pane gone, drop delivery");
                continue;
            };
            let Some(src) = self
                .tabs
                .get_mut(src_ti)
                .and_then(|t| t.panes.get_mut(src_pi))
            else {
                continue;
            };
            src.terminal.poll_oob_cwd_query();
            if !src.terminal.oob_refresh_finished() {
                keep.push(job);
                need_repaint = true;
                continue;
            }
            let refreshed = src.terminal.take_oob_refresh_cwd();
            let Some(cwd) = refreshed.filter(|c| !c.trim().is_empty()) else {
                log::debug!("oob cwd inherit: refresh empty, keep cached startup cd");
                continue;
            };
            let Some((dest_ti, dest_pi)) = crate::ui::tab_pane::pane_location_by_token(
                &self.tabs,
                &job.dest_session_id,
                job.dest_pane_token,
            ) else {
                log::debug!("oob cwd inherit: dest pane gone or index drifted, drop delivery");
                continue;
            };
            // 再确认仍是登记时的 session（token 已唯一，session_id 双重保险）。
            let Some(dest) = self
                .tabs
                .get_mut(dest_ti)
                .and_then(|t| t.panes.get_mut(dest_pi))
            else {
                continue;
            };
            if dest.session_id != job.dest_session_id || dest.pane_token != job.dest_pane_token {
                log::debug!("oob cwd inherit: dest identity mismatch, drop delivery");
                continue;
            }
            if !job.same_session && job.origin.is_none() {
                log::debug!("oob cwd inherit: cross-session without origin, skip");
                continue;
            }
            // 只更新尚未发出的 pending，保留 Match / Unconditional；已发出则不重新 arm。
            if dest.terminal.update_pending_startup_directory(&cwd) {
                log::debug!("oob cwd inherit: update pending startup cd: {cwd}");
                need_repaint = true;
            } else {
                log::debug!(
                    "oob cwd inherit: pending already sent or never armed, keep as-is"
                );
            }
        }
        self.pending_inherit_cwd = keep;
        if need_repaint {
            if self.pending_inherit_cwd.is_empty() {
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
    }

    fn open_new_tab_from_selection(&mut self, ctx: &egui::Context) {
        let Some(ref sid) = self.selected_session_id else {
            let t = crate::platform::accel("T");
            let n = crate::platform::accel("N");
            self.notify_auto(match crate::i18n::language(ctx) {
                crate::i18n::UiLanguage::En => format!(
                    "Pick a connection first (sidebar or the + menu), then {t}. {n} adds a new profile.",
                ),
                crate::i18n::UiLanguage::Zh => format!(
                    "先在左侧或标签栏「+」里选一台，再按 {t} 新开标签；{n} 是新建连接配置",
                ),
            });
            return;
        };
        let Some(session) = self.session_manager.get_session(sid).cloned() else {
            self.notify_auto(
                crate::i18n::tr(ctx, "Selected session not found", "未找到所选会话").to_string(),
            );
            return;
        };
        // #392 / #419：先用缓存 cwd 建窗；源带外刷新异步完成后投递真实目录。
        let source = self
            .active_tab
            .and_then(|i| self.active_pane_idx(i).map(|p| (i, p)));
        let inherited_cwd =
            source.and_then(|(i, p)| self.refresh_source_cwd_for_inherit(ctx, i, p));
        self.open_new_tab_for_session_with_cwd(ctx, &session, inherited_cwd);
        if let Some((si, sp)) = source {
            let dest_tab = self.tabs.len().saturating_sub(1);
            self.track_inherit_cwd_delivery(si, sp, dest_tab, 0);
        }
    }

    /// #392：同 [`Self::open_new_tab_for_session`]，可带继承目录。
    ///
    /// 若调用方已发起源会话带外刷新，应在本函数返回后
    /// [`Self::track_inherit_cwd_delivery`]（见 ⌘T / 侧栏复制等入口）。
    pub(crate) fn open_new_tab_for_session_with_cwd(
        &mut self,
        ctx: &egui::Context,
        session: &crate::core::SessionConfig,
        cwd: Option<String>,
    ) {
        self.selected_session_id = Some(session.id.clone());
        self.pending_new_tab_cwd = cwd;
        self.push_tab_connecting(ctx, session);
    }

    /// 为指定连接再开一个终端标签（与侧栏点选聚焦已有标签不同）。
    pub(crate) fn open_new_tab_for_session(
        &mut self,
        ctx: &egui::Context,
        session: &crate::core::SessionConfig,
    ) {
        self.selected_session_id = Some(session.id.clone());
        self.push_tab_connecting(ctx, session);
    }

    /// 终端列内查找条(非浮动 Window，避免标题栏占满宽)。返回 `true` 表示关闭。
    fn show_terminal_search_bar(
        &mut self,
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
    ) -> bool {
        use eframe::egui::{Key, RichText};
        let bar_h = theme.size_terminal_search_bar_h();
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, bar_h), egui::Sense::hover());
        ui.painter().rect_filled(rect, 0.0, theme.chrome_bar_fill());
        ui.painter().hline(
            rect.x_range(),
            rect.top(),
            egui::Stroke::new(1.0, theme.border_divider_color()),
        );

        let ctx = ui.ctx().clone();
        let detail = if self.current_terminal().is_none() {
            crate::i18n::tr(&ctx, "Open a terminal tab first", "请先打开终端标签").to_string()
        } else if self.terminal_search.query.is_empty() {
            crate::i18n::tr(
                &ctx,
                "Matches terminal buffer (incl. scrollback)",
                "匹配终端缓冲(含 scrollback)",
            )
            .to_string()
        } else if self.terminal_search.hits.is_empty() {
            crate::i18n::tr(&ctx, "No matches", "无匹配").to_string()
        } else {
            let hit = self.terminal_search.hits[self.terminal_search.cur];
            match crate::i18n::language(&ctx) {
                crate::i18n::UiLanguage::En => format!(
                    "{}/{} · line {} col {}",
                    self.terminal_search.cur + 1,
                    self.terminal_search.hits.len(),
                    hit.line.0,
                    hit.column + 1
                ),
                crate::i18n::UiLanguage::Zh => format!(
                    "第 {}/{} · 行{} 列{}",
                    self.terminal_search.cur + 1,
                    self.terminal_search.hits.len(),
                    hit.line.0,
                    hit.column + 1
                ),
            }
        };

        let mut close = false;
        let inner = rect.shrink2(egui::vec2(theme.spacing_region_pad_x(), 0.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            ui.set_height(bar_h);
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                close = true;
            }
            if ui.input(|i| i.key_pressed(Key::F3) && i.modifiers.shift) {
                self.terminal_search_step(-1);
            } else if ui.input(|i| i.key_pressed(Key::F3)) {
                self.terminal_search_step(1);
            }
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = theme.spacing_status_left_gap();
                ui.label(
                    RichText::new(crate::i18n::tr(&ctx, "Find", "查找"))
                        .size(theme.font_size_panel_title())
                        .color(theme.text_secondary()),
                );
                let search_id = egui::Id::unique("mistterm_terminal_search_input");
                let input_w = (ui.available_width() * 0.22).clamp(96.0, 200.0);
                let resp = crate::ui::chrome::form_singleline_field(
                    ui,
                    theme,
                    search_id,
                    &mut self.terminal_search.query,
                    crate::i18n::tr(&ctx, "Keyword…", "关键词…"),
                    input_w,
                    false,
                );
                if self.terminal_search.pending_focus {
                    resp.request_focus();
                    self.terminal_search.pending_focus = false;
                }
                if resp.changed() {
                    self.rebuild_terminal_search_matches();
                }
                if resp.has_focus()
                    && ui.ctx().input(|i| i.key_pressed(Key::Enter))
                    && !self.terminal_search.hits.is_empty()
                {
                    self.terminal_search_step(1);
                }
                if crate::ui::chrome::form_checkbox(ui, theme, &mut self.terminal_search.ignore_case, "Aa")
                    .on_hover_text(crate::i18n::tr(&ctx, "Ignore case", "忽略大小写"))
                    .changed()
                {
                    self.rebuild_terminal_search_matches();
                }
                if crate::ui::chrome::chrome_small_icon_button(
                    ui,
                    theme,
                    crate::ui::icons::IconId::ChevronLeft,
                )
                .on_hover_text(crate::i18n::tr(
                    &ctx,
                    "Previous (Shift + F3)",
                    "上一个 (Shift + F3)",
                ))
                .clicked()
                {
                    self.terminal_search_step(-1);
                }
                if crate::ui::chrome::chrome_small_icon_button(
                    ui,
                    theme,
                    crate::ui::icons::IconId::ChevronRight,
                )
                .on_hover_text(crate::i18n::tr(
                    &ctx,
                    "Next (F3 / Enter)",
                    "下一个 (F3 / Enter)",
                ))
                .clicked()
                {
                    self.terminal_search_step(1);
                }
                if crate::ui::chrome::close_icon_button(ui, theme).clicked() {
                    close = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(detail)
                            .size(theme.font_size_small())
                            .color(theme.text_tertiary()),
                    );
                });
            });
        });
        close
    }


    fn apply_right_dock_ssh_cta(
        &mut self,
        action: crate::ui::chrome::RightDockSshGateAction,
    ) {
        use crate::ui::chrome::RightDockSshGateAction;
        match action {
            RightDockSshGateAction::None => {}
            RightDockSshGateAction::OpenExistingConnection => {
                self.dialog_flags.open_existing_connection = true;
            }
            RightDockSshGateAction::NewSshSession => {
                self.dialog_flags.new_session = true;
            }
        }
    }

    /// 切换右侧 SFTP 文件浏览器。
    pub(crate) fn toggle_sftp_panel(&mut self, ctx: &egui::Context) {
        if self.show_sftp_panel {
            self.close_all_right_dock_panels();
        } else if self.ensure_right_dock_allowed_or_warn(ctx) {
            // #350：本机标签也打开面板，由 SSH 门闩空态给出「打开已有 / 新建」下一步。
            self.open_right_dock_panel(ActiveRightDock::Sftp);
            self.sftp_last_tab = None;
            if !self.current_terminal().is_some_and(|t| t.is_local_shell()) {
                self.sftp_panel.request_list_on_open();
            }
        }
    }

    /// display-link 点击跳转 SFTP（#90）：预置目标目录后开面板。
    /// 借用 `request_list_on_open` 的首次加载路径：先设 cwd，打开时 spawn_list 直达。
    fn open_display_link_sftp(&mut self, ctx: &egui::Context, path: &str) {
        if self.current_terminal().is_some_and(|t| t.is_local_shell()) {
            self.notify_warn(crate::i18n::tr(
                ctx,
                "Remote file links need a remote host session.",
                "远端文件链接需要先打开一台远端主机会话。",
            ));
            return;
        }
        if !self.ensure_right_dock_allowed_or_warn(ctx) {
            return;
        }
        // 含文件名的路径缩到父目录，避免把文件当 cwd 去 list。
        let dir = crate::modules::display_link::sftp_list_dir(path);
        if !self.show_sftp_panel {
            self.open_right_dock_panel(ActiveRightDock::Sftp);
            self.sftp_last_tab = None;
        }
        self.sftp_panel.jump_to_remote_dir(std::path::PathBuf::from(dir));
        self.sftp_panel.request_list_on_open();
    }

    /// 切换右侧命令片段侧栏。
    pub(crate) fn toggle_fragment_sidebar(&mut self, ctx: &egui::Context) {
        if self.fragment_state.show_fragment_panel {
            self.close_all_right_dock_panels();
        } else if self.ensure_right_dock_allowed_or_warn(ctx) {
            self.open_right_dock_panel(ActiveRightDock::Fragment);
        }
    }

    /// 沉浸式模式（原「隐藏活动栏」）：藏左侧活动栏与顶栏菜单，会话标签抬到顶栏；
    /// 开启时同步收起连接列表。
    pub(crate) fn toggle_activity_rail(&mut self) {
        self.activity_rail_collapsed = !self.activity_rail_collapsed;
        if self.activity_rail_collapsed {
            self.sidebar_collapsed = true;
            self.sidebar_user_dismissed_responsive = true;
        }
    }

    /// 主题切换后：立刻清终端布局缓存并重绘。
    /// 下一帧 `apply_current_theme` 仍会再清一次（幂等），保证任何切换入口都不漏。
    pub(crate) fn invalidate_terminals_after_theme_change(&mut self, ctx: &egui::Context) {
        self.clear_terminal_visual_layout_caches();
        ctx.request_repaint();
    }

    /// Win/Linux 沉浸式关掉系统标题栏，退出时恢复；macOS 保持系统边框。
    pub(crate) fn sync_window_decorations_for_immersive(
        &mut self,
        ctx: &egui::Context,
        immersive: bool,
    ) {
        if cfg!(target_os = "macos") {
            return;
        }
        let want_decorated = !immersive;
        if self.window_decorated_applied == Some(want_decorated) {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(want_decorated));
        self.window_decorated_applied = Some(want_decorated);
    }

    /// 切换右侧系统监控面板。
    pub(crate) fn toggle_monitor_panel(&mut self, ctx: &egui::Context) {
        if self.show_monitor_panel {
            self.close_all_right_dock_panels();
        } else if self.ensure_right_dock_allowed_or_warn(ctx) {
            self.open_right_dock_panel(ActiveRightDock::Monitor);
        }
    }

    /// #251：上升沿告警 → 系统通知 / 声音 / 面板内 Toast；权限被拒则降级说明。
    fn dispatch_monitor_alert_notifications(&mut self, ctx: &egui::Context) {
        let risen = self.monitor_panel.take_pending_rising_alerts();
        if risen.is_empty() {
            return;
        }
        let mode = self.app_settings.monitor_alert.notify_mode;
        let dispatch = crate::core::dispatch_for_mode(mode);
        let title = crate::i18n::tr(ctx, "Monitor alert", "监控告警").to_string();
        let mut body = risen.join("\n");
        let open_label = crate::i18n::tr(ctx, "Open monitor", "打开监控").to_string();

        // 首次系统通知：权限说明并进正文（避免另弹 Toast 抢占告警）。
        if matches!(dispatch, crate::core::AlertDispatch::TrySystemNotify)
            && !self.app_settings.monitor_alert.permission_hint_dismissed
        {
            self.app_settings.monitor_alert.permission_hint_dismissed = true;
            let _ = self.app_settings.save();
            let hint = crate::i18n::tr(
                ctx,
                "Tip: allow OS notification permission so alerts reach you when the panel is closed. Change mode in Preferences.",
                "提示：请允许系统通知权限，面板关闭时也能收到告警。可在偏好中改推送方式。",
            );
            body = format!("{body}\n{hint}");
        }

        match dispatch {
            crate::core::AlertDispatch::PanelOnly => {
                if !self.show_monitor_panel {
                    self.push_monitor_open_toast(&title, &body, &open_label);
                }
            }
            crate::core::AlertDispatch::PlaySound => {
                crate::platform::desktop_notify::play_alert_sound();
                if !self.show_monitor_panel {
                    self.push_monitor_open_toast(&title, &body, &open_label);
                }
            }
            crate::core::AlertDispatch::TrySystemNotify => {
                let result = crate::platform::desktop_notify::send_desktop_notification(
                    &title,
                    &body,
                    true,
                );
                match result {
                    crate::platform::desktop_notify::DesktopNotifyResult::Sent => {
                        if !self.show_monitor_panel {
                            self.push_monitor_open_toast(&title, &body, &open_label);
                        }
                    }
                    crate::platform::desktop_notify::DesktopNotifyResult::DeniedOrUnavailable => {
                        if !self.app_settings.monitor_alert.permission_denied_explained {
                            self.app_settings.monitor_alert.permission_denied_explained = true;
                            let _ = self.app_settings.save();
                        }
                        let degrade = crate::i18n::tr(
                            ctx,
                            "System notification unavailable — showing in-app alert. Check OS permission or switch mode in Preferences.",
                            "系统通知不可用，已降级为应用内告警。请检查系统权限，或在偏好中改推送方式。",
                        );
                        let text = format!("{body}\n{degrade}");
                        self.push_monitor_open_toast(&title, &text, &open_label);
                    }
                }
            }
        }
    }

    fn push_monitor_open_toast(&mut self, title: &str, body: &str, open_label: &str) {
        if self.has_pending_action_toast() {
            return;
        }
        self.push_action_toast_titled(
            ToastKind::Warn,
            title,
            body,
            ToastAction::OpenMonitor,
            open_label,
        );
    }


    /// 切换右侧端口转发面板。
    pub(crate) fn toggle_port_forward_panel(&mut self, ctx: &egui::Context) {
        if self.show_port_forward_panel {
            self.close_all_right_dock_panels();
        } else if self.ensure_right_dock_allowed_or_warn(ctx) {
            // #350：本机标签也打开面板，空态可行动。
            self.open_right_dock_panel(ActiveRightDock::PortForward);
        }
    }

    fn active_tab_session_profile(&self) -> Option<SessionConfig> {
        let sid = self
            .active_tab
            .and_then(|i| self.tabs.get(i))
            .map(|t| t.primary_session_id())?;
        self.session_manager.get_session(&sid).cloned()
    }

    // P3（#301）核实结论：面板→宿主的 take_pending_* 通道已按面板分组住在各自的
    // poll_* 方法（本方法 / dispatch_monitor_alert_notifications / poll_connect_audit_from_tabs /
    // poll_ai_agent_ops / poll_postmortem_save / append_terminal_output_logs 等），
    // drain 时序与登录/渲染顺序耦合，纯搬家无位移可做；勿在此统一队列（会改处理顺序）。

    fn poll_port_forward_panel(&mut self) {
        if let Some(save) = self.port_forward_panel.take_pending_save() {
            self.apply_port_forward_save(save);
        }
        if let Some(remove) = self.port_forward_panel.take_pending_remove() {
            self.apply_port_forward_remove(remove);
        }
        for audit in self.port_forward_panel.take_pending_audits() {
            self.record_port_forward_audit(audit);
        }
        use std::collections::HashSet;
        let live_ssh: HashSet<_> = self
            .tabs
            .iter()
            .filter_map(|tab| {
                tab.active_terminal().and_then(|t| {
                    if t.is_connected() {
                        t.ssh_session_id()
                    } else {
                        None
                    }
                })
            })
            .collect();
        self.port_forward_panel.retain_live_sessions(&live_ssh);
        if let Some(t) = self.current_terminal() {
            if t.is_connected() {
                if let (Some(ssh_id), Some(profile), Some(mgr)) = (
                    t.ssh_session_id(),
                    self.active_tab_session_profile(),
                    t.ssh_manager_clone(),
                ) {
                    self.port_forward_panel
                        .tick_active_session(ssh_id, &profile, &mgr);
                }
            }
        }
    }

    fn record_port_forward_audit(
        &mut self,
        req: crate::ui::port_forward_panel::PortForwardAuditRequest,
    ) {
        let action = if req.started {
            req.kind.audit_action_start()
        } else {
            req.kind.audit_action_stop()
        };
        let mut ev = AuditEvent::new(AuditCategory::Session, action, AuditOutcome::Success)
            .with_detail(req.kind.audit_detail());
        if let Some(host) = req.host {
            ev = ev.with_host(host);
        }
        if let Some(sid) = req.session_profile_id {
            ev = ev.with_session(sid);
        }
        self.audit_logger.record(ev);
    }

    fn apply_port_forward_save(
        &mut self,
        save: crate::ui::port_forward_panel::PortForwardSaveRequest,
    ) {
        let kind = save.kind;
        let id = save.session_profile_id;
        self.session_manager
            .patch_session(&id, |session| match kind {
                PortForwardKind::Local(f) => {
                    append_local_forward_line(&mut session.local_forwards_text, &f);
                }
                PortForwardKind::Remote(f) => {
                    append_remote_forward_line(&mut session.remote_forwards_text, &f);
                }
                PortForwardKind::Dynamic(f) => {
                    append_dynamic_forward_line(&mut session.dynamic_forwards_text, &f);
                }
            });
    }

    /// 删除转发配置行（#268 Delete；#91 重连复活由删除而非「停止」承担）。
    fn apply_port_forward_remove(
        &mut self,
        remove: crate::ui::port_forward_panel::PortForwardRemoveRequest,
    ) {
        let kind = remove.kind;
        let id = remove.session_profile_id;
        self.session_manager
            .patch_session(&id, |session| match kind {
                PortForwardKind::Local(f) => {
                    remove_local_forward_line(&mut session.local_forwards_text, &f);
                }
                PortForwardKind::Remote(f) => {
                    remove_remote_forward_line(&mut session.remote_forwards_text, &f);
                }
                PortForwardKind::Dynamic(f) => {
                    remove_dynamic_forward_line(&mut session.dynamic_forwards_text, &f);
                }
            });
    }

    pub(crate) fn toggle_ai_panel(&mut self, ctx: &egui::Context) {
        if self.show_ai_panel {
            self.close_all_right_dock_panels();
        } else if self.ensure_right_dock_allowed_or_warn(ctx) {
            self.open_right_dock_panel(ActiveRightDock::Ai);
            // 打开即聚焦草稿：符合「点开就能打字」；并交出终端 IME，避免全角/Ctrl 漏进 PTY。
            for tab in &mut self.tabs {
                for pane in tab.panes_mut() {
                    pane.terminal.release_keyboard_for_ui_input(ctx);
                }
            }
            self.ai_panel.focus_draft_input(ctx);
        }
    }

    pub(crate) fn send_terminal_selection_to_ai(&mut self, ctx: &egui::Context) {
        let text = self
            .current_terminal()
            .map(|t| t.selected_text())
            .unwrap_or_default();
        if text.trim().is_empty() {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Select text in the terminal first",
                    "请先在终端选中内容",
                )
                .to_string(),
            );
            return;
        }
        self.ai_panel.attach_context(text);
        self.ai_panel.focus_draft_input(ctx);
        if self.ensure_right_dock_allowed_or_warn(ctx) {
            self.open_right_dock_panel(ActiveRightDock::Ai);
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Terminal selection attached to AI",
                    "终端选区已附带至 AI",
                )
                .to_string(),
            );
        }
    }

    pub(crate) fn attach_terminal_tail_to_ai(&mut self, ctx: &egui::Context, max_lines: usize) {
        let text = self
            .current_terminal()
            .map(|t| t.tail_plain_text(max_lines))
            .unwrap_or_default();
        if text.trim().is_empty() {
            self.notify_auto(
                crate::i18n::tr(ctx, "Terminal buffer is empty", "终端缓冲区为空").to_string(),
            );
            return;
        }
        self.ai_panel
            .attach_context_labeled(Some("terminal_tail"), text);
        self.ai_panel.focus_draft_input(ctx);
        if self.ensure_right_dock_allowed_or_warn(ctx) {
            self.open_right_dock_panel(ActiveRightDock::Ai);
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Last terminal output attached to AI",
                    "终端最近输出已附带至 AI",
                )
                .to_string(),
            );
        }
    }

    pub(crate) fn attach_recent_failure_to_ai(&mut self, ctx: &egui::Context) {
        let records = match crate::core::exec_history::read_recent_records(50) {
            Ok(r) => r,
            Err(_) => Vec::new(),
        };
        let failures: Vec<_> = records.into_iter().filter(|r| !r.ok).collect();
        if failures.is_empty() {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "No recent execution failures found in log",
                    "未在日志中检测到最近的执行报错",
                )
                .to_string(),
            );
            return;
        }

        let mut formatted = String::from("### 最近执行失败记录（来自结构化执行日志）:\n\n");
        for (idx, f) in failures.iter().rev().take(3).enumerate() {
            formatted.push_str(&format!(
                "**[{}] 目标: `{}` | 命令: `{}` | 退出码: {:?}**\n",
                idx + 1,
                f.target,
                f.command,
                f.exit_code
            ));
            if !f.output_summary.trim().is_empty() {
                formatted.push_str("```\n");
                formatted.push_str(f.output_summary.trim());
                formatted.push_str("\n```\n\n");
            }
        }

        self.ai_panel
            .attach_context_labeled(Some("recent_failure"), formatted);
        self.ai_panel.focus_draft_input(ctx);
        if self.ensure_right_dock_allowed_or_warn(ctx) {
            self.open_right_dock_panel(ActiveRightDock::Ai);
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Recent failure log attached to AI",
                    "最近报错日志已附带至 AI",
                )
                .to_string(),
            );
        }
    }

    /// 终端「发送到 AI」与 AI 面板桥接：把面板/终端 pending 意图写入 ActionBus。
    pub(crate) fn process_ai_bridge(&mut self, ctx: &egui::Context) {
        use crate::ui::action::AppAction;

        self.sync_ai_chat_session();
        self.ai_panel
            .set_session_context(self.build_ai_session_context());

        if let Some(idx) = self.active_tab {
            if let Some(tab) = self.tabs.get_mut(idx) {
                if let Some(pane) = tab.active_pane_mut() {
                    let session_name = self
                        .session_manager
                        .get_session(&pane.session_id)
                        .map(|s| s.name.clone());
                    self.ai_panel
                        .attach_session_meta(pane.terminal.ai_session_meta(session_name));
                    if pane.terminal.take_pending_send_to_ai() {
                        let text = pane
                            .terminal
                            .take_pending_send_to_ai_text()
                            .unwrap_or_else(|| pane.terminal.selected_text());
                        self.action_bus.dispatch(AppAction::AiAttachContext {
                            source: None,
                            text,
                        });
                    }
                    if pane.terminal.take_pending_send_tail_to_ai() {
                        self.action_bus
                            .dispatch(AppAction::AttachTerminalTailToAi(50));
                    }
                    // 「生成复盘」（#67）：取终端尾部 + 本次会话引用的 Runbook，
                    // 后台跑 AI 生成 Markdown 草稿；完成后打开预览，人确认后才入库。
                    if self.ai_panel.take_postmortem_request() {
                        self.start_postmortem_generation(ctx);
                    }
                }
            }
        }
        if self.monitor_panel.take_pending_send_to_ai() {
            if let Some(text) = self.monitor_panel.snapshot_for_ai() {
                self.action_bus.dispatch(AppAction::AiAttachContext {
                    source: Some("monitor".into()),
                    text,
                });
            } else {
                self.notify_auto(
                    crate::i18n::tr(
                        ctx,
                        "No monitor data yet; wait for a refresh",
                        "尚无监控数据，请等待刷新",
                    )
                    .to_string(),
                );
                self.action_bus
                    .dispatch(AppAction::OpenRightDock(crate::ui::action::RightDockKind::Ai));
            }
        }
        if self.session_log_dialog.take_pending_send_to_ai() {
            if let Some(text) = self.session_log_dialog.content_for_ai() {
                self.action_bus.dispatch(AppAction::AiAttachContext {
                    source: Some("session_log".into()),
                    text,
                });
            } else {
                self.notify_auto(
                    crate::i18n::tr(ctx, "Session log is empty", "会话日志为空").to_string(),
                );
                self.action_bus
                    .dispatch(AppAction::OpenRightDock(crate::ui::action::RightDockKind::Ai));
            }
        }
        if self.ai_panel.take_attach_terminal_tail_request() {
            self.action_bus
                .dispatch(AppAction::AttachTerminalTailToAi(50));
        }
        if self.ai_panel.take_attach_selection_request() {
            self.action_bus
                .dispatch(AppAction::AttachTerminalSelectionToAi);
        }
        if self.ai_panel.take_attach_recent_failure_request() {
            self.action_bus.dispatch(AppAction::AttachRecentFailureToAi);
        }
        if let Some(cmd) = self.ai_panel.take_command_for_terminal() {
            self.action_bus
                .dispatch(AppAction::AiExecTerminalCommand(cmd));
        }
        self.poll_ai_agent_ops(ctx);
    }

    /// 集中处理 ActionBus 中的事件队列（单向数据流）
    pub(crate) fn process_actions(&mut self, ctx: &egui::Context) {
        use crate::ui::action::{AppAction, NotificationLevel, RightDockKind};
        let mut actions = Vec::new();
        while let Some(act) = self.action_bus.pop() {
            actions.push(act);
        }

        for act in actions {
            match act {
                AppAction::ConnectSession(target) => {
                    if let Some(session) = self
                        .session_manager
                        .list_sessions()
                        .iter()
                        .find(|s| s.id == target || s.name == target || s.host == target)
                        .cloned()
                    {
                        self.push_tab_connecting(ctx, &session);
                    }
                }
                AppAction::OpenRightDock(kind) => {
                    let dock = match kind {
                        RightDockKind::Ai => ActiveRightDock::Ai,
                        RightDockKind::Monitor => ActiveRightDock::Monitor,
                        RightDockKind::Sftp => ActiveRightDock::Sftp,
                    };
                    if self.ensure_right_dock_allowed_or_warn(ctx) {
                        self.open_right_dock_panel(dock);
                    }
                }
                AppAction::CloseRightDock => {
                    self.close_all_right_dock_panels();
                }
                AppAction::CopyToClipboard(text) => {
                    if let Ok(mut cb) = arboard::Clipboard::new() {
                        let _ = cb.set_text(text);
                    }
                }
                AppAction::Notify { message, level } => match level {
                    NotificationLevel::Info | NotificationLevel::Success => {
                        self.notify_auto(message);
                    }
                    NotificationLevel::Warning | NotificationLevel::Error => {
                        self.notify_error(message);
                    }
                },
                AppAction::AiAttachContext { source, text } => {
                    self.ai_panel.attach_context_labeled(source.as_deref(), text);
                    self.ai_panel.focus_draft_input(ctx);
                    if self.ensure_right_dock_allowed_or_warn(ctx) {
                        self.open_right_dock_panel(ActiveRightDock::Ai);
                    }
                }
                AppAction::AiExecTerminalCommand(cmd) => {
                    self.handle_ai_apply_to_terminal(ctx, cmd);
                }
                AppAction::AttachTerminalSelectionToAi => {
                    self.send_terminal_selection_to_ai(ctx);
                }
                AppAction::AttachTerminalTailToAi(lines) => {
                    self.attach_terminal_tail_to_ai(ctx, lines);
                }
                AppAction::AttachRecentFailureToAi => {
                    self.attach_recent_failure_to_ai(ctx);
                }
                AppAction::OpenQuickConnectDialog => {
                    self.dialog_flags.new_session = true;
                }
                AppAction::OpenSnippetsDialog => {
                    self.fragment_state.show_fragments_dialog = true;
                }
            }
        }
    }

    /// v2：AI 面板多机 Agent — 更新目标数、门闩、启动/回收批量结果。
    fn poll_ai_agent_ops(&mut self, ctx: &egui::Context) {
        use crate::ui::action::AppAction;

        // 工作台下钻：经 ActionBus 开 Tab 连接
        if let Some(host_endpoint) = self.ai_panel.take_pending_connect_host() {
            self.action_bus
                .dispatch(AppAction::ConnectSession(host_endpoint));
        }

        let mut targets = self.build_agent_batch_targets(ctx);
        if let Some(filter) = self.ai_panel.agent_target_filter() {
            let f = filter.to_lowercase();
            targets.retain(|t| {
                t.label.to_lowercase().contains(&f) || t.group.to_lowercase().contains(&f)
            });
        }
        self.ai_panel.set_agent_target_count(targets.len());

        if let Some(rx) = &self.agent_batch_rx {
            match rx.try_recv() {
                Ok((command, rows, intent, rationale, gate_level, gate_armed, fail_fast)) => {
                    self.agent_batch_rx = None;
                    crate::core::exec_history::record_batch_rows(&command, &rows, "gui_agent");
                    if let Some(team_id) = self.team_service.state.current_team_id.as_deref() {
                        self.team_service.spawn_batch_exec_report(
                            team_id,
                            intent,
                            command.clone(),
                            rationale,
                            gate_level,
                            gate_armed,
                            fail_fast,
                            &rows,
                        );
                    }
                    self.ai_panel.apply_agent_batch_results(&command, rows);
                    ctx.request_repaint();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.agent_batch_rx = None;
                    self.ai_panel.abort_agent_with_message(
                        crate::i18n::tr(
                            ctx,
                            "Multi-host run channel disconnected.",
                            "多机执行通道已断开。",
                        )
                        .to_string(),
                    );
                }
            }
        }

        let Some(command) = self.ai_panel.take_pending_agent_exec() else {
            return;
        };
        if self.agent_batch_rx.is_some() {
            self.ai_panel.abort_agent_with_message(
                crate::i18n::tr(
                    ctx,
                    "Another multi-host run is still in progress.",
                    "已有多机任务在执行中。",
                )
                .to_string(),
            );
            return;
        }
        if targets.is_empty() {
            self.ai_panel.abort_agent_with_message(
                crate::i18n::tr(
                    ctx,
                    "No hosts available. Save sessions or sign in to a team with servers.",
                    "没有可用主机。请先保存会话，或登录含服务器的团队。",
                )
                .to_string(),
            );
            return;
        }

        let audit = self.local_audit_for_send(&command);
        let decision = gate_decision(audit, &command, false);
        match decision.level {
            crate::core::GateLevel::L0Block => {
                self.record_cmd_audit_event(
                    "command.blocked",
                    &command,
                    &decision.audit,
                    AuditOutcome::Denied,
                );
                self.ai_panel
                    .abort_agent_with_message(format!("L0 {}\n`{command}`", decision.message));
                return;
            }
            crate::core::GateLevel::L2 => {
                if !self.ai_panel.agent_l2_armed() {
                    self.ai_panel.arm_agent_l2(decision.message);
                    return;
                }
            }
            crate::core::GateLevel::L1 => {}
        }

        if self.app_settings.control_plane_plans {
            if let Some(team_id) = self.team_service.state.current_team_id.clone() {
                if self.start_agent_control_plane(ctx, command.clone(), &targets, &team_id) {
                    return;
                }
            }
        }
        self.start_agent_batch_exec(ctx, command, &targets);
    }

    /// Team-server targets → mist-server Plan/Lease/Run. Returns false to fall back to local SSH.
    fn start_agent_control_plane(
        &mut self,
        ctx: &egui::Context,
        command: String,
        targets: &[BatchTarget],
        team_id: &str,
    ) -> bool {
        use crate::core::controlplane::{
            infer_environment, ControlPlaneClient, CreatePlanRequest, PlanStep,
        };
        use crate::core::team::TeamRole;

        let mut host_ids = Vec::new();
        let mut tags = Vec::new();
        let mut labels: Vec<(String, String)> = Vec::new();
        for t in targets {
            let Some(key) = t.id.strip_prefix(TEAM_TARGET_PREFIX) else {
                continue;
            };
            let Some(server) = self
                .team_service
                .current_team_servers()
                .into_iter()
                .find(|s| s.list_key() == key)
            else {
                continue;
            };
            if server.id.is_empty() {
                continue;
            }
            let href = format!("host:{}", server.id);
            host_ids.push(href.clone());
            labels.push((href, t.label.clone()));
            tags.extend(server.tags.clone());
        }
        if host_ids.is_empty() {
            return false;
        }

        let api_base = self.team_service.api_base();
        let bearer = match self.team_service.access_token_for_api() {
            Ok(t) => t,
            Err(e) => {
                self.ai_panel
                    .abort_agent_with_message(format!("自动执行登录失败: {e}"));
                return true;
            }
        };
        let auto_approve = self.team_service.state.current_role() == TeamRole::Admin;
        let readonly = !crate::core::agent::looks_like_mutate_command(&command);
        let environment = infer_environment(&tags);
        let (intent, rationale, l2_armed) = self.ai_panel.current_agent_plan_meta();
        let is_mutate = !readonly;
        let gate_level = if is_mutate {
            "L2_MUTATE".to_string()
        } else {
            "L1_READONLY".to_string()
        };
        let fail_fast = is_mutate;

        self.audit_logger.record(
            AuditEvent::new(AuditCategory::Session, "agent.cp_exec", AuditOutcome::Success)
                .with_detail(serde_json::json!({
                    "hosts": host_ids.len(),
                    "environment": environment,
                    "command_preview": command_preview(&command, 120),
                })),
        );
        self.ai_panel.mark_agent_awaiting_approval(
            crate::core::controlplane::CP_APPROVAL_BUDGET_SECS,
        );

        let req = CreatePlanRequest {
            intent: if intent.trim().is_empty() {
                "MistTerm agent".into()
            } else {
                intent.clone()
            },
            environment,
            steps: vec![PlanStep {
                effector: "ssh".into(),
                targets: host_ids,
                command: command.clone(),
                readonly,
            }],
        };
        let team_id = team_id.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        self.agent_batch_rx = Some(rx);
        std::thread::spawn(move || {
            let result = (|| {
                let client = ControlPlaneClient::new(&api_base).map_err(|e| e)?;
                client.execute_plan_blocking(
                    &team_id,
                    &bearer,
                    &req,
                    &labels,
                    auto_approve,
                    crate::core::controlplane::CP_APPROVAL_BUDGET_SECS,
                )
            })();
            match result {
                Ok((cmd, rows)) => {
                    let _ = tx.send((
                        cmd,
                        rows,
                        intent,
                        rationale,
                        gate_level,
                        l2_armed,
                        fail_fast,
                    ));
                }
                Err(e) => {
                    let _ = tx.send((
                        command,
                        vec![BatchExecRow {
                            target_id: "cp".into(),
                            label: "control-plane".into(),
                            ok: false,
                            exit_code: None,
                            output: String::new(),
                            error: Some(e),
                            duration_ms: 0,
                        }],
                        intent,
                        rationale,
                        gate_level,
                        l2_armed,
                        fail_fast,
                    ));
                }
            }
        });
        ctx.request_repaint();
        true
    }

    fn start_agent_batch_exec(
        &mut self,
        ctx: &egui::Context,
        command: String,
        targets: &[BatchTarget],
    ) {
        let mut jobs = Vec::new();
        for t in targets {
            let id = t.id.clone();
            if let Some(key) = id.strip_prefix(TEAM_TARGET_PREFIX) {
                let Some(server) = self
                    .team_service
                    .current_team_servers()
                    .into_iter()
                    .find(|s| s.list_key() == key)
                else {
                    continue;
                };
                let session = self.team_server_to_session(ctx, &server);
                let label = format!("{} · {}", server.name, server.host);
                match self.session_to_ssh_config(&session) {
                    Ok(config) => jobs.push(BatchExecJob {
                        target_id: id,
                        label,
                        config,
                    }),
                    Err(e) => {
                        self.ai_panel.abort_agent_with_message(format!(
                            "{} {}: {e}",
                            crate::i18n::tr(ctx, "Credential error for", "凭据错误："),
                            label
                        ));
                        return;
                    }
                }
            } else if let Some(session) = self.session_manager.get_session(&id) {
                let label = format!("{} · {}", session.name, session.host);
                match self.session_to_ssh_config(session) {
                    Ok(config) => jobs.push(BatchExecJob {
                        target_id: id,
                        label,
                        config,
                    }),
                    Err(e) => {
                        self.ai_panel.abort_agent_with_message(format!(
                            "{} {}: {e}",
                            crate::i18n::tr(ctx, "Credential error for", "凭据错误："),
                            label
                        ));
                        return;
                    }
                }
            }
        }
        if jobs.is_empty() {
            self.ai_panel.abort_agent_with_message(
                crate::i18n::tr(
                    ctx,
                    "Could not build SSH jobs for selected hosts.",
                    "无法为所选主机构建 SSH 任务。",
                )
                .to_string(),
            );
            return;
        }

        self.audit_logger.record(
            AuditEvent::new(AuditCategory::Session, "agent.exec", AuditOutcome::Success)
                .with_detail(serde_json::json!({
                    "hosts": jobs.len(),
                    "command_preview": command_preview(&command, 120),
                })),
        );
        self.ai_panel.mark_agent_executing();
        let (intent, rationale, l2_armed) = self.ai_panel.current_agent_plan_meta();
        let is_mutate = crate::core::agent::looks_like_mutate_command(&command);
        let gate_level = if is_mutate {
            "L2_MUTATE".to_string()
        } else {
            "L1_READONLY".to_string()
        };
        let fail_fast = is_mutate;
        let parallel = 8usize;
        let (tx, rx) = std::sync::mpsc::channel();
        self.agent_batch_rx = Some(rx);
        let cmd = command.clone();
        std::thread::spawn(move || {
            let rows = if is_mutate {
                crate::core::run_batch_serial_fail_fast(jobs, cmd.clone())
            } else {
                crate::core::run_batch_parallel(jobs, cmd.clone(), parallel)
            };
            let _ = tx.send((cmd, rows, intent, rationale, gate_level, l2_armed, fail_fast));
        });
        ctx.request_repaint();
    }

    fn build_ai_session_context(&self) -> AiContext {
        let mut ai_ctx = AiContext::from_history(&self.command_history, 10);
        // 无可靠 exit code：优先用终端尾部错误样输出推断失败命令
        if let Some(idx) = self.active_tab {
            if let Some(tab) = self.tabs.get(idx) {
                if let Some(pane) = tab.active_pane() {
                    let tail = pane.terminal.tail_plain_text(40);
                    if AiContext::looks_like_error_output(&tail) {
                        if let Some(entry) = self.command_history.entries_newest_first().next() {
                            ai_ctx.last_failed_command = Some(entry.command.clone());
                        }
                    }
                }
            }
        }
        if ai_ctx.last_failed_command.is_none() {
            if let Some(entry) = self.command_history.entries_newest_first().next() {
                if !entry.success {
                    ai_ctx.last_failed_command = Some(entry.command.clone());
                }
            }
        }
        if let Some(idx) = self.active_tab {
            if let Some(tab) = self.tabs.get(idx) {
                if let Some(pane) = tab.active_pane() {
                    let selected = pane.terminal.selected_text();
                    if !selected.trim().is_empty() {
                        ai_ctx.selected_text = Some(selected);
                    }
                    let tail = pane.terminal.tail_plain_text(40);
                    if !tail.trim().is_empty() {
                        ai_ctx.last_output = Some(tail.clone());
                        if ai_ctx.error_output.is_none()
                            && (ai_ctx.last_failed_command.is_some()
                                || AiContext::looks_like_error_output(&tail))
                        {
                            ai_ctx.error_output = Some(tail);
                        }
                    }
                    let session_name = self
                        .session_manager
                        .get_session(&pane.session_id)
                        .map(|s| s.name.clone());
                    let meta = pane.terminal.ai_session_meta(session_name);
                    if let Some(host) = meta.host {
                        ai_ctx.hostname = Some(host.clone());
                        if let Some(user) = meta.username {
                            ai_ctx.ssh_info = Some(SshInfo {
                                host,
                                port: 22,
                                user,
                            });
                        }
                    }
                }
            }
        }
        ai_ctx
    }

    fn sync_ai_chat_session(&mut self) {
        let key = self
            .active_tab
            .and_then(|idx| self.tabs.get(idx))
            .and_then(|tab| tab.active_pane())
            .map(|pane| format!("session_{}", pane.session_id))
            .unwrap_or_else(|| "global".to_string());
        let persist = self.app_settings.ai.persist_chats;
        self.ai_panel.sync_tab_session_key(key, persist);
    }

    /// 同一时刻最多保留一层的业务弹窗；打开任一层前先收起其它层。
    fn close_competing_business_dialogs_for(&mut self, target: BusinessDialog) {
        if target != BusinessDialog::Preferences {
            self.dialog_flags.preferences = false;
        }
        if target != BusinessDialog::SnippetLibrary {
            self.fragment_state.fragment_library.open = false;
        }
        if target != BusinessDialog::CommandHistory {
            self.command_history_overlay.open = false;
        }
        if target != BusinessDialog::PasteHistory {
            self.fragment_state.paste_history_overlay.open = false;
        }
        if target != BusinessDialog::RuleManager {
            self.rule_manager_dialog.open = false;
        }
        if target != BusinessDialog::TeamFragmentEditor {
            self.fragment_state.team_fragment_editor.open = false;
        }
        if target != BusinessDialog::CredentialEditor {
            self.credential_panel.close_form();
        }
    }

    pub(crate) fn open_preferences_dialog(&mut self) {
        self.close_competing_business_dialogs_for(BusinessDialog::Preferences);
        self.dialog_flags.preferences = true;
    }

    pub(crate) fn open_snippet_library_dialog(&mut self) {
        self.close_competing_business_dialogs_for(BusinessDialog::SnippetLibrary);
        self.fragment_state.fragment_library.open = true;
    }

    pub(crate) fn open_rule_manager_dialog(&mut self) {
        self.close_competing_business_dialogs_for(BusinessDialog::RuleManager);
        self.rule_manager_dialog
            .open_output_trigger(&self.output_trigger_rules);
    }

    pub(crate) fn menu_open_paste_history(&mut self, ctx: &egui::Context) {
        self.close_competing_business_dialogs_for(BusinessDialog::PasteHistory);
        self.fragment_state.paste_history_overlay.open_new();
        if let Some(idx) = self.active_tab {
            if let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) {
                pane.terminal.release_keyboard_for_overlay();
            }
        }
        ctx.request_repaint();
    }

    fn paste_history_text_to_active(&mut self, ctx: &egui::Context, text: &str) {
        let Some(idx) = self.active_tab else {
            self.notify_auto(
                crate::i18n::tr(ctx, "Open a terminal tab first", "请先打开终端标签").to_string(),
            );
            return;
        };
        if let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) {
            pane.terminal.paste_from_history(text, ctx);
        }
    }

    /// 各窗格里已经完整写入 PTY 的粘贴。偏好关闭时丢掉，不再写入。
    fn poll_paste_history_notes(&mut self) {
        let remember = self.app_settings.remember_paste_history;
        let mut notes = Vec::new();
        for tab in &mut self.tabs {
            for pane in tab.panes.iter_mut() {
                notes.extend(pane.terminal.take_paste_history_notes());
            }
        }
        if !remember {
            return;
        }
        for note in notes {
            self.fragment_state.paste_history.record_note(note);
        }
    }

    pub(crate) fn menu_open_command_history(&mut self, ctx: &egui::Context) {
        if self
            .current_terminal()
            .map(|t| t.is_connected())
            .unwrap_or(false)
        {
            self.close_competing_business_dialogs_for(BusinessDialog::CommandHistory);
            self.command_history_overlay.open_new();
        } else {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Connect to a terminal first to use command history",
                    "请先连接终端后再使用命令历史",
                )
                .to_string(),
            );
        }
    }

    pub(crate) fn menu_copy_terminal(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.active_tab else {
            self.notify_auto(
                crate::i18n::tr(ctx, "Open a terminal tab first", "请先打开终端标签").to_string(),
            );
            return;
        };
        let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) else {
            return;
        };
        if let Some(text) = pane.terminal.menu_copy_to_clipboard(ctx) {
            self.notify_auto(crate::ui::terminal::TerminalView::copy_toast_label(ctx, &text));
        } else {
            self.notify_auto(
                crate::i18n::tr(ctx, "Terminal has nothing to copy", "终端无内容可复制")
                    .to_string(),
            );
        }
        ctx.request_repaint();
    }

    /// 终端复制快捷键：仅复制选区(macOS ⌘C，Win/Linux Ctrl+Shift+C)。
    fn copy_active_terminal_selection_shortcut(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) else {
            return;
        };
        // 提示放到帧末：先核对本帧结束时交给系统剪贴板的确实是这段文字。
        if let Some(text) = pane.terminal.shortcut_copy_to_clipboard(ctx) {
            self.pending_terminal_copy = Some(text);
            ctx.request_repaint();
        }
    }

    /// 帧末核对键盘复制：若本帧别的输入框把剪贴板输出改掉了(曾经的 ⌘C 失效原因)，
    /// 重新写回选区再提示。egui 0.37 起 `copied_text` 改为 `OutputCommand::CopyText` 队列，
    /// 系统剪贴板取**最后**一条；0.37 迁移时曾误写成 `any(== text)`（条件反了，#336）。
    fn finish_terminal_copy_shortcut(&mut self, ctx: &egui::Context) {
        let Some(text) = self.pending_terminal_copy.take() else {
            return;
        };
        let effective = ctx.output(|o| {
            o.commands.iter().rev().find_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
        });
        if effective.as_ref() != Some(&text) {
            log::warn!("terminal copy: clipboard text was overwritten in the same frame; re-applying");
            // arboard 直写，避开同帧再被其它 CopyText 盖掉（与右键「复制全部」同路径）。
            if let Ok(mut clip) = arboard::Clipboard::new() {
                let _ = clip.set_text(text.clone());
            }
            ctx.copy_text(text.clone());
        }
        self.notify_auto(crate::ui::terminal::TerminalView::copy_toast_label(ctx, &text));
    }

    pub(crate) fn menu_paste_to_terminal(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.active_tab else {
            self.notify_auto(
                crate::i18n::tr(ctx, "Open a terminal tab first", "请先打开终端标签").to_string(),
            );
            return;
        };
        if let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) {
            let text = pane.terminal.menu_paste_text_from_clipboard();
            if !text.is_empty() {
                pane.terminal.paste_text(&text, ctx);
                self.notify_auto(crate::ui::terminal::TerminalView::paste_toast_label(ctx, &text));
            }
        }
    }

    pub(crate) fn menu_select_all_terminal(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.active_tab else {
            return;
        };
        if let Some(pane) = self.tabs.get_mut(idx).and_then(|t| t.active_pane_mut()) {
            pane.terminal.menu_select_all();
            ctx.request_repaint();
        }
    }

    pub(crate) fn open_report_issue(&mut self, ctx: &egui::Context) {
        let url = crate::platform::github_new_issue_url(crate::platform::APP_VERSION);
        if !crate::platform::open_url(&url) {
            self.notify_auto(
                crate::i18n::tr(ctx, "Failed to open browser", "无法打开浏览器").to_string(),
            );
        }
    }

    pub(crate) fn open_hang_report_folder(&mut self, ctx: &egui::Context) {
        let Ok(dir) = crate::core::ensure_hang_report_dir() else {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Failed to prepare hang report folder",
                    "无法准备卡顿日志目录",
                )
                .to_string(),
            );
            return;
        };
        if crate::platform::reveal_directory(&dir) {
            self.notify_auto(match crate::i18n::language(ctx) {
                crate::i18n::UiLanguage::En => {
                    format!("Opened hang reports folder: {}", dir.display())
                }
                crate::i18n::UiLanguage::Zh => {
                    format!("已打开卡顿日志目录：{}", dir.display())
                }
            });
        } else {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Failed to open hang report folder",
                    "无法打开卡顿日志目录",
                )
                .to_string(),
            );
        }
    }

    pub(crate) fn copy_recent_hang_report_summary(&mut self, ctx: &egui::Context) {
        let Some(out) = self.build_recent_hang_summary_text(ctx) else {
            self.notify_auto(
                crate::i18n::tr(ctx, "No local hang reports yet", "暂无本地卡顿日志").to_string(),
            );
            return;
        };
        ctx.copy_text(out);
        self.notify_auto(
            crate::i18n::tr(
                ctx,
                "Copied recent hang summary to clipboard",
                "已复制最近卡顿摘要到剪贴板",
            )
            .to_string(),
        );
    }

    pub(crate) fn open_issue_with_recent_hang_summary(&mut self, ctx: &egui::Context) {
        let Some(summary) = self.build_recent_hang_summary_text(ctx) else {
            self.notify_auto(
                crate::i18n::tr(ctx, "No local hang reports yet", "暂无本地卡顿日志").to_string(),
            );
            return;
        };
        let url = crate::platform::github_new_issue_url_with_body(
            crate::platform::APP_VERSION,
            "UI freeze diagnostics",
            &summary,
        );
        if !crate::platform::open_url(&url) {
            self.notify_auto(
                crate::i18n::tr(ctx, "Failed to open browser", "无法打开浏览器").to_string(),
            );
        } else {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Opened issue form with hang summary",
                    "已打开并预填卡顿摘要的 Issue 表单",
                )
                .to_string(),
            );
        }
    }

    fn build_recent_hang_summary_text(&self, ctx: &egui::Context) -> Option<String> {
        fn hang_severity(stale_ms: u64, threshold_ms: u64, is_zh: bool) -> &'static str {
            if threshold_ms == 0 {
                return if is_zh { "未知" } else { "unknown" };
            }
            let ratio = stale_ms as f64 / threshold_ms as f64;
            if ratio >= 2.0 {
                if is_zh {
                    "重"
                } else {
                    "high"
                }
            } else if ratio >= 1.4 {
                if is_zh {
                    "中"
                } else {
                    "medium"
                }
            } else {
                if is_zh {
                    "轻"
                } else {
                    "low"
                }
            }
        }

        fn local_time_text(ts_ms: u64) -> String {
            let t = std::time::UNIX_EPOCH + std::time::Duration::from_millis(ts_ms);
            chrono::DateTime::<chrono::Local>::from(t)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        }

        let dir = crate::core::hang_report_dir();
        let mut files: Vec<(std::time::SystemTime, std::path::PathBuf)> = match fs::read_dir(&dir) {
            Ok(rd) => rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
                .map(|p| {
                    let t = p
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                    (t, p)
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        files.sort_by(|a, b| b.0.cmp(&a.0));
        let files = files.into_iter().take(10).collect::<Vec<_>>();
        if files.is_empty() {
            return None;
        }
        let is_zh = crate::i18n::language(ctx) == crate::i18n::UiLanguage::Zh;
        let mut out = String::new();
        if is_zh {
            out.push_str("# MistTerm 卡顿摘要(最近 10 条)\n");
            out.push_str(&format!("目录：`{}`\n\n", dir.display()));
            out.push_str("| 文件 | 本地时间 | 时间戳(ms) | 卡顿等级 | 卡顿时长(ms) | 阈值(ms) | Tabs/Active | 面板状态 | 状态栏 |\n");
            out.push_str("|---|---|---:|---|---:|---:|---|---|---|\n");
        } else {
            out.push_str("# MistTerm hang summary (latest 10)\n");
            out.push_str(&format!("Directory: `{}`\n\n", dir.display()));
            out.push_str("| File | local_time | timestamp_ms | severity | stale_for_ms | threshold_ms | tabs/active | panel_state | status |\n");
            out.push_str("|---|---|---:|---|---:|---:|---|---|---|\n");
        }
        for (_mtime, path) in files {
            let raw = match fs::read_to_string(&path) {
                Ok(s) => s,
                Err(_) => continue,
            };
            let v: serde_json::Value = match serde_json::from_str(&raw) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let ts = v
                .get("timestamp_unix_ms")
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
            let local_time = local_time_text(ts);
            let stale = v.get("stale_for_ms").and_then(|x| x.as_u64()).unwrap_or(0);
            let threshold = v.get("threshold_ms").and_then(|x| x.as_u64()).unwrap_or(0);
            let severity = hang_severity(stale, threshold, is_zh);
            let status = v
                .get("snapshot")
                .and_then(|s| s.get("status_message"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .replace('|', "\\|")
                .replace('\n', " ");
            let panel_state = v
                .get("snapshot")
                .and_then(|s| s.get("panel_state"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .replace('|', "\\|")
                .replace('\n', " ");
            let tabs = v
                .get("snapshot")
                .and_then(|s| s.get("tabs_count"))
                .and_then(|x| x.as_u64())
                .unwrap_or(0);
            let active_tab = v
                .get("snapshot")
                .and_then(|s| s.get("active_tab"))
                .map(|x| x.to_string())
                .unwrap_or_else(|| "null".to_string());
            let tabs_active = format!("{tabs}/{active_tab}");
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown.json")
                .replace('|', "\\|");
            out.push_str(&format!(
                "| {name} | {local_time} | {ts} | {severity} | {stale} | {threshold} | {tabs_active} | {panel_state} | {status} |\n"
            ));
        }
        Some(out)
    }

    pub(crate) fn menu_open_session_log_browser(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.active_tab else {
            self.notify_auto(
                crate::i18n::tr(ctx, "Open a terminal tab first", "请先打开终端标签").to_string(),
            );
            return;
        };
        let session_id = self.tabs[idx].primary_session_id();
        // #349：本机标签不在 session_manager 里，勿把 local:N 当标题；用标签人话名。
        let name = self
            .session_manager
            .get_session(&session_id)
            .map(|s| s.name.clone())
            .or_else(|| {
                self.tabs.get(idx).and_then(|t| {
                    t.panes
                        .iter()
                        .find(|p| p.session_id == session_id)
                        .map(|p| p.title.clone())
                        .filter(|s| !s.trim().is_empty())
                })
            })
            .unwrap_or_else(|| {
                if crate::core::session::is_local_session_id(&session_id) {
                    crate::i18n::tr(ctx, "Local Shell", "本机终端").to_string()
                } else {
                    session_id.clone()
                }
            });
        self.flush_session_log_buffers_for_session(&session_id);
        self.session_log_dialog
            .open_for(ctx, &session_id, &name, &self.session_log_settings);
    }

    fn toggle_terminal_search(&mut self) {
        self.terminal_search.open = !self.terminal_search.open;
        if self.terminal_search.open {
            self.terminal_search.pending_focus = true;
            self.rebuild_terminal_search_matches();
        } else {
            self.terminal_search.pending_focus = false;
            self.sync_terminal_search_highlight();
        }
    }

    fn sync_terminal_search_highlight(&mut self) {
        let q_len = self.terminal_search.query.chars().count();
        if !self.terminal_search.open || self.terminal_search.query.is_empty() || q_len == 0 {
            if let Some(t) = self.current_terminal_mut() {
                t.set_search_highlight(None);
            }
            return;
        }
        let Some(hit) = self
            .terminal_search.hits
            .get(self.terminal_search.cur)
            .copied()
        else {
            if let Some(t) = self.current_terminal_mut() {
                t.set_search_highlight(None);
            }
            return;
        };
        if let Some(t) = self.current_terminal_mut() {
            let highlight = t
                .reveal_search_hit(hit)
                .map(|(line, col)| (line, col, q_len));
            t.set_search_highlight(highlight);
        }
    }

    fn terminal_search_step(&mut self, delta: isize) {
        if self.terminal_search.hits.is_empty() {
            return;
        }
        let n = self.terminal_search.hits.len();
        self.terminal_search.cur = if delta >= 0 {
            (self.terminal_search.cur + 1) % n
        } else {
            (self.terminal_search.cur + n - 1) % n
        };
        self.sync_terminal_search_highlight();
    }

    fn rebuild_terminal_search_matches(&mut self) {
        self.terminal_search.hits.clear();
        let Some(t) = self.current_terminal() else {
            self.terminal_search.cur = 0;
            self.sync_terminal_search_highlight();
            return;
        };
        if self.terminal_search.query.is_empty() {
            self.terminal_search.cur = 0;
            self.sync_terminal_search_highlight();
            return;
        }
        self.terminal_search.hits = t.search_all(
            &self.terminal_search.query,
            self.terminal_search.ignore_case,
        );
        if self.terminal_search.hits.is_empty() {
            self.terminal_search.cur = 0;
        } else {
            self.terminal_search.cur = self
                .terminal_search.cur
                .min(self.terminal_search.hits.len() - 1);
        }
        self.sync_terminal_search_highlight();
    }

    /// 选择会话
    pub fn select_session(&mut self, ctx: &egui::Context, session_id: &str) {
        self.selected_session_id = Some(session_id.to_string());

        if let Some(idx) = self
            .tabs
            .iter()
            .position(|t| t.primary_session_id() == session_id)
        {
            self.active_tab = Some(idx);
            return;
        }

        if let Some(session) = self.session_manager.get_session(session_id).cloned() {
            self.push_tab_connecting(ctx, &session);
        }
    }

    /// 打开主机 / 本机终端后收起连接栏，把画面留给终端。
    pub(crate) fn collapse_connection_sidebar(&mut self) {
        self.sidebar_collapsed = true;
        self.sidebar_user_dismissed_responsive = true;
    }

    /// 创建并连接会话
    /// 打开 `ssh://` 链接：已保存的主机直接连接；没保存过的打开「新建会话」并填好主机、端口、用户名。
    fn open_ssh_url(
        &mut self,
        ctx: &egui::Context,
        url: Result<crate::core::ssh_url::SshUrl, String>,
    ) {
        let url = match url {
            Ok(u) => u,
            Err(e) => {
                self.notify_warn(format!(
                    "{}{e}",
                    crate::i18n::tr(ctx, "Cannot open the ssh:// link: ", "打不开这个 ssh:// 链接：")
                ));
                return;
            }
        };
        self.audit_logger.record(
            AuditEvent::new(AuditCategory::Session, "session.open_ssh_url", AuditOutcome::Success)
                .with_host(&url.host)
                .with_detail(serde_json::json!({ "port": url.port })),
        );
        if url.had_password {
            self.notify_warn(
                crate::i18n::tr(
                    ctx,
                    "The link contained a password; it was ignored.",
                    "链接里带了密码，没有使用。",
                )
                .to_string(),
            );
        }
        let saved = crate::core::ssh_url::match_saved_session(&url, self.session_manager.list_sessions()).cloned();
        if let Some(session) = saved {
            self.selected_session_id = Some(session.id.clone());
            self.push_tab_connecting(ctx, &session);
            return;
        }
        self.reset_new_session_form();
        self.new_session_form.name = url.display();
        self.new_session_form.host = url.host.clone();
        self.new_session_form.port = url.port;
        self.new_session_form.port_str = url.port.to_string();
        self.new_session_form.username = url.user.clone().unwrap_or_default();
        self.dialog_flags.new_session = true;
        self.notify_auto(match crate::i18n::language(ctx) {
            crate::i18n::UiLanguage::En => format!(
                "{} is not saved yet. Fill in the password (or choose a key), then click Save & connect.",
                url.display()
            ),
            crate::i18n::UiLanguage::Zh => format!(
                "{} 还没保存过。填上密码（或选择私钥）后点「保存并连接」。",
                url.display()
            ),
        });
    }

    fn create_and_connect_session(&mut self, ctx: &egui::Context) {
        if self.new_session_form.name.is_empty() || self.new_session_form.host.is_empty() {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Enter session name and host",
                    "请填写会话名称和主机地址",
                )
                .to_string(),
            );
            return;
        }

        // 创建会话
        let session = self.session_manager.create_session(
            &self.new_session_form.name,
            &self.new_session_form.host,
            self.new_session_form.port,
            &self.new_session_form.username,
            &self.new_session_form.password,
            &self.new_session_form.group,
            &self.new_session_form.private_key_path,
        );
        let sid = session.id.clone();
        let backend = self.new_session_form.vault.to_backend(&self.app_settings.vault);
        let proxy_jump = self.new_session_form.proxy_jump.trim().to_string();
        let proxy_command = self.new_session_form.proxy_command.trim().to_string();
        let local_forwards_text = self.new_session_form.local_forwards_text.clone();
        let remote_forwards_text = self.new_session_form.remote_forwards_text.clone();
        let dynamic_forwards_text = self.new_session_form.dynamic_forwards_text.clone();
        let post_connect_command = self.new_session_form.post_connect_command.trim().to_string();
        self.session_manager.patch_session(&sid, |s| {
            s.proxy_jump = proxy_jump.clone();
            s.proxy_command = proxy_command.clone();
            s.use_ssh_agent = self.new_session_form.use_ssh_agent || self.new_session_form.auth_mode.is_fido2();
            s.auth_mode = self.new_session_form.auth_mode;
            s.local_forwards_text = local_forwards_text;
            s.remote_forwards_text = remote_forwards_text;
            s.dynamic_forwards_text = dynamic_forwards_text;
            s.post_connect_command = post_connect_command;
            s.color_tag = self.new_session_form.color_tag.clone();
            if !matches!(backend, SecretBackend::LocalEncrypted) {
                s.secret_backend = backend.clone();
                if backend.is_vault() {
                    s.password.clear();
                }
            }
        });
        self.audit_logger.record(
            AuditEvent::new(
                AuditCategory::Session,
                "session.create",
                AuditOutcome::Success,
            )
            .with_session(&sid)
            .with_host(&session.host),
        );

        // 选择会话
        self.selected_session_id = Some(sid.clone());
        if let Some(updated) = self.session_manager.get_session(&sid).cloned() {
            self.push_tab_connecting(ctx, &updated);
        }
        self.reset_new_session_form();
    }

    /// 重置新建会话表单
    fn reset_new_session_form(&mut self) {
        self.new_session_form.name.clear();
        self.new_session_form.host.clear();
        self.new_session_form.port = 22;
        self.new_session_form.port_str = "22".to_string();
        self.new_session_form.username.clear();
        self.new_session_form.password.clear();
        self.new_session_form.group = crate::i18n::Locale::from(self.app_settings.ui_language)
            .tr("Default", "默认")
            .to_string();
        self.new_session_form.color_tag.clear();
        self.new_session_form.private_key_path.clear();
        self.new_session_form.use_ssh_agent = true;
        self.new_session_form.auth_mode = crate::core::session::SessionAuthMode::Standard;
        self.new_session_form.validation_attempted = false;
        self.new_session_form.proxy_jump.clear();
        self.new_session_form.proxy_command.clear();
        self.new_session_form.local_forwards_text.clear();
        self.new_session_form.remote_forwards_text.clear();
        self.new_session_form.dynamic_forwards_text.clear();
        self.new_session_form.post_connect_command.clear();
        self.new_session_form.vault = VaultSecretForm::default();
    }

    /// 删除会话
    pub fn delete_session(&mut self, ctx: &egui::Context, session_id: &str) {
        let display = self
            .session_manager
            .get_session(session_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| session_id.to_string());
        for t in &mut self.tabs {
            for pane in t.panes.iter_mut() {
                if pane.session_id == session_id {
                    pane.terminal.disconnect();
                }
            }
        }
        self.audit_logger.record(
            AuditEvent::new(
                AuditCategory::Session,
                "session.delete",
                AuditOutcome::Success,
            )
            .with_session(session_id)
            .with_detail(serde_json::json!({ "name": display })),
        );
        self.session_manager.delete_session(session_id);
        self.tabs
            .retain(|t| !t.panes.iter().any(|p| p.session_id == session_id));
        if let Some(idx) = self.active_tab {
            if idx >= self.tabs.len() {
                self.active_tab = self.tabs.len().checked_sub(1);
            }
        }
        if self.selected_session_id.as_ref() == Some(&session_id.to_string()) {
            self.selected_session_id = None;
            if let Some(active) = self.active_tab {
                self.selected_session_id = self.tabs.get(active).map(|t| t.primary_session_id());
            }
        }
        self.notify_auto(format!(
            "{} {}",
            crate::i18n::tr(ctx, "Session deleted:", "已删除会话："),
            display
        ));
    }

    fn open_edit_session_dialog(&mut self, session_id: &str) {
        if let Some(session) = self.session_manager.get_session(session_id).cloned() {
            self.edit_session_form.id = Some(session.id);
            self.edit_session_form.name = session.name;
            self.edit_session_form.host = session.host;
            self.edit_session_form.port = session.port;
            self.edit_session_form.port_str = session.port.to_string();
            self.edit_session_form.username = session.username;
            // FUNCTIONAL_SPEC §1.3.3：不将真实密码填入 UI。
            // 仅当确实存有非空密码时才预填掩码哨兵；密钥 / Agent / vault
            // 等无密码会话留空，配合「可留空」占位提示，避免看起来像已设密码。
            self.edit_session_form.password =
                crate::ui::session_form::edit_password_field_initial(&session.password);
            self.edit_session_form.group = session.group;
            self.edit_session_form.private_key_path = session.private_key_path;
            self.edit_session_form.use_ssh_agent = session.use_ssh_agent;
            self.edit_session_form.auth_mode = session.auth_mode;
            self.edit_session_form.color_tag = session.color_tag.clone();
            self.edit_session_form.keepalive_enabled = session.keepalive_enabled;
            self.edit_session_form.keepalive_interval_secs = session.keepalive_interval_secs;
            self.edit_session_form.keepalive_count_max = session.keepalive_count_max;
            self.edit_session_form.keepalive_auto_reconnect = session.keepalive_auto_reconnect;
            self.edit_session_form.proxy_jump = session.proxy_jump.clone();
            self.edit_session_form.proxy_command = session.proxy_command.clone();
            self.edit_session_form.local_forwards_text = session.local_forwards_text.clone();
            self.edit_session_form.remote_forwards_text = session.remote_forwards_text.clone();
            self.edit_session_form.dynamic_forwards_text = session.dynamic_forwards_text.clone();
            self.edit_session_form.post_connect_command = session.post_connect_command.clone();
            self.edit_session_form.vault = VaultSecretForm::from_backend(
                &session.secret_backend,
                &self.app_settings.vault.default_mount,
            );
            self.dialog_flags.edit_session = true;
        }
    }

    fn save_edit_session(&mut self, ctx: &egui::Context) {
        let Some(session_id) = self.edit_session_form.id.clone() else {
            return;
        };

        if self.edit_session_form.name.is_empty() || self.edit_session_form.host.is_empty() {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Session name and host cannot be empty",
                    "会话名称和主机地址不能为空",
                )
                .to_string(),
            );
            return;
        }

        // 编辑前的端点快照：既用来判断「端口改没改」，也用来找出被列表去重藏起来的同端点副本。
        let old = self.session_manager.get_session(&session_id).map(|s| {
            (
                s.host.clone(),
                s.port,
                s.username.clone(),
                s.password.clone(),
            )
        });
        let old_host = old.as_ref().map(|o| o.0.clone()).unwrap_or_default();
        let old_port = old.as_ref().map(|o| o.1).unwrap_or(0);
        let old_username = old.as_ref().map(|o| o.2.clone()).unwrap_or_default();
        let old_password = old.as_ref().map(|o| o.3.clone()).unwrap_or_default();

        // 连接列表按 host+port+user 合并行：同端点的重复保存记录被折叠成一行显示。
        // 编辑只落到「代表」那一条时，副本仍留旧端点，保存后端点不同就会冒出一行同名旧记录。
        // 这里把被折叠的副本端点一并同步（只同步端点，不动 name/group，避免改掉另一份配置）。
        let hidden_dup_ids: Vec<String> = if old_port == 0 {
            Vec::new()
        } else {
            self.session_manager
                .list_sessions()
                .iter()
                .filter(|s| {
                    s.id != session_id
                        && s.port == old_port
                        && s.host.eq_ignore_ascii_case(&old_host)
                        && s.username.eq_ignore_ascii_case(&old_username)
                })
                .map(|s| s.id.clone())
                .collect()
        };
        // 端口改动不会影响已经连着的窗口：只在重连时才用新端点，得说清楚。
        let has_live_tab = self.tabs.iter().any(|t| {
            t.panes
                .iter()
                .any(|p| p.session_id == session_id && p.terminal.is_connected())
        });

        // 空或掩码哨兵 = 沿用旧密码（从未设过密码的会话保存后仍为空，
        // 不会把 "****" 写成真实密码）；其它输入 = 替换为新密码。
        let password_to_store = crate::ui::session_form::edit_password_to_store(
            &self.edit_session_form.password,
            &old_password,
        );

        let updated = self.session_manager.update_session(
            &session_id,
            &self.edit_session_form.name,
            &self.edit_session_form.host,
            self.edit_session_form.port,
            &self.edit_session_form.username,
            &password_to_store,
            &self.edit_session_form.group,
            &self.edit_session_form.private_key_path,
        );

        if updated {
            let color = self.edit_session_form.color_tag.clone();
            let ka_on = self.edit_session_form.keepalive_enabled;
            let ka_int = self.edit_session_form.keepalive_interval_secs;
            let ka_max = self.edit_session_form.keepalive_count_max;
            let ka_ar = self.edit_session_form.keepalive_auto_reconnect;
            let backend = self.edit_session_form.vault.to_backend(&self.app_settings.vault);
            let _ = self.session_manager.patch_session(&session_id, |s| {
                s.color_tag = color;
                s.keepalive_enabled = ka_on;
                s.keepalive_interval_secs = ka_int;
                s.keepalive_count_max = ka_max;
                s.keepalive_auto_reconnect = ka_ar;
                s.proxy_jump = self.edit_session_form.proxy_jump.trim().to_string();
                s.proxy_command = self.edit_session_form.proxy_command.trim().to_string();
                s.use_ssh_agent =
                    self.edit_session_form.use_ssh_agent || self.edit_session_form.auth_mode.is_fido2();
                s.auth_mode = self.edit_session_form.auth_mode;
                s.local_forwards_text = self.edit_session_form.local_forwards_text.clone();
                s.remote_forwards_text = self.edit_session_form.remote_forwards_text.clone();
                s.dynamic_forwards_text = self.edit_session_form.dynamic_forwards_text.clone();
                s.post_connect_command = self.edit_session_form.post_connect_command.trim().to_string();
                s.secret_backend = backend.clone();
                if backend.is_vault() {
                    s.password.clear();
                }
            });
            self.audit_logger.record(
                AuditEvent::new(
                    AuditCategory::Session,
                    "session.update",
                    AuditOutcome::Success,
                )
                .with_session(&session_id)
                .with_host(&self.edit_session_form.host),
            );
            // 被折叠的同端点副本跟着换端点，否则列表会分裂出同名旧行。
            for dup_id in &hidden_dup_ids {
                let host = self.edit_session_form.host.clone();
                let port = self.edit_session_form.port;
                let username = self.edit_session_form.username.clone();
                let _ = self.session_manager.patch_session(dup_id, |s| {
                    s.host = host.clone();
                    s.port = port;
                    s.username = username.clone();
                });
            }
            let port_changed = old_port != 0 && self.edit_session_form.port != old_port;
            let mut toast = format!(
                "{} {}",
                crate::i18n::tr(ctx, "Session updated:", "已更新会话："),
                self.edit_session_form.name
            );
            if port_changed && has_live_tab {
                toast.push_str(&format!(
                    " · {}",
                    crate::i18n::tr(
                        ctx,
                        "port change applies after reconnect",
                        "端口已保存，已连接的标签仍是旧端口，重连后生效"
                    )
                ));
            }
            self.notify_auto(toast);
            if self.selected_session_id.as_deref() == Some(session_id.as_str()) {
                // 保存配置不该顺带发起一次连接：这里只刷新选中态，已有标签才切过去。
                // （select_session 在没有标签时会新建并连接，改个端口就把人拽进重连，不合适。）
                if let Some(idx) = self
                    .tabs
                    .iter()
                    .position(|t| t.primary_session_id() == session_id)
                {
                    self.active_tab = Some(idx);
                }
            }
            self.dialog_flags.edit_session = false;
        } else {
            self.notify_error(
                crate::i18n::tr(ctx, "Failed to update session", "更新会话失败").to_string(),
            );
        }
    }

    /// 注册命令片段栏槽位(须在 Central 之前)。实际 UI 见 [`show_fragment_panel_foreground`]。
    fn show_fragment_panel(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
        dock_col_w: f32,
    ) {
        let (def_w, min_w, max_w) = layout_util::right_dock_resize_bounds(dock_col_w);
        let panel = egui::Panel::right(layout_util::FRAGMENT_PANEL_ID)
            .default_size(def_w)
            .min_size(min_w)
            .max_size(max_w)
            .resizable(true)
            .show_separator_line(false)
            // 仅占布局宽；勿在此绘制内容(CentralPanel 后绘会盖住)。内容在 Foreground Area 重绘。
            .frame(crate::ui::chrome::right_dock_placeholder_frame(theme))
            .show(ui, |ui| {
                let h = ui.available_height().max(1.0);
                let w = ui.available_width().max(1.0);
                ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
            });
        let dock_inset = theme.spacing_right_dock_screen_inset();
        // #287: egui 0.37 Panel::show still returns InnerResponse; prefer response.rect.
        // PanelState is keyed by parent_scope.with(salt), not Id::unique (see side_panel_state_rect).
        let slot = {
            let placed = layout_util::side_panel_place_slot(ctx, &panel.response, dock_col_w, dock_inset);
            if placed.is_positive() && placed.width() >= 48.0 {
                Some(placed)
            } else {
                None
            }
        };
        if let Some(slot) = slot {
            crate::ui::chrome::paint_right_dock_slot_gap(ctx, theme, slot);
            self.fragment_state.fragment_panel_slot_rect = Some(slot);
            layout_util::record_right_dock_panel_rect(&slot, &mut self.right_dock_outer_left_x);
        }
        let _ = theme;
    }

    /// Central 之后绘制命令片段(egui 规定 Central 最后绘制，会盖住同层 SidePanel 的像素)。
    pub(crate) fn show_fragment_panel_foreground(
        &mut self,
        ctx: &egui::Context,
        theme: &crate::ui::theme::Theme,
    ) {
        if !self.fragment_state.show_fragment_panel {
            return;
        }
        let screen = ctx.content_rect();
        let dock_inset = theme.spacing_right_dock_screen_inset();
        let Some(slot) = layout_util::right_dock_foreground_slot(
            self.fragment_state.fragment_panel_slot_rect,
            ctx,
            layout_util::FRAGMENT_PANEL_ID,
            layout_util::SidePanelProfile::Fragment,
            None,
            dock_inset,
        ) else {
            return;
        };
        let geom = crate::ui::chrome::prepare_right_dock_foreground_geom(slot, screen, theme);
        let layer_id = crate::ui::chrome::right_dock_foreground_layer_id("mistterm_fragment_fg");
        crate::ui::chrome::paint_right_dock_foreground_shell(ctx, layer_id, geom.paint, theme);
        crate::ui::chrome::show_right_dock_foreground_body(
            "mistterm_fragment_fg",
            ctx,
            theme,
            &geom,
            layout_util::SidePanelProfile::Fragment,
            |ui, panel_w| {
                self.show_fragment_panel_contents(ui, theme, panel_w);
            },
        );
    }

    /// 命令片段面板正文(§5 扁平列表 + 四标签)。
    fn show_fragment_panel_contents(
        &mut self,
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
        panel_w: f32,
    ) {
        self.fragment_state.fragment_filter_category = match self.fragment_state.fragment_filter_category.as_str() {
            "常用" | "frequent" => "frequent".to_string(),
            "全部" | "all" => "all".to_string(),
            "Docker" => "Docker".to_string(),
            "K8s" => "K8s".to_string(),
            _ => "all".to_string(),
        };
        ui.set_max_width(panel_w);

        let prev_gap_y = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        theme.frame_right_dock_header_band().show(ui, |ui| {
            let ctx_ref = ui.ctx().clone();
            if crate::ui::chrome::dock_panel_title_close_only(
                ui,
                theme,
                crate::ui::icons::IconId::Fragment,
                crate::i18n::tr(&ctx_ref, "Command snippets", "命令片段"),
                crate::i18n::tr(
                    &ctx_ref,
                    "Close command snippets sidebar",
                    "关闭命令片段侧栏",
                ),
            ) {
                self.fragment_state.show_fragment_panel = false;
            }
        });
        crate::ui::chrome::right_dock_header_divider(ui, theme);
        ui.spacing_mut().item_spacing.y = prev_gap_y;
        ui.add_space(theme.spacing_dock_section_gap());

        // 这里必须用 `form_singleline_field`(有框)且不要走 `panel_search_row/search_field`：
        // 后两者会引入额外外边距或行高壳层，导致「命令片段」顶部节奏与 SFTP 不一致。
        crate::ui::chrome::form_singleline_field(
            ui,
            theme,
            Self::id_fragment_panel_search(),
            &mut self.fragment_state.fragment_search_query,
            crate::i18n::tr(ui.ctx(), "Search snippets…", "搜索片段 / 我们怎么…"),
            panel_w,
            false,
        );
        ui.add_space(theme.spacing_dock_control_gap());

        self.fragment_panel_actions(ui, theme);
        self.fragment_panel_scope_and_filters(ui, theme);
        self.fragment_panel_list(ui, theme, panel_w);
    }

    /// 动作按钮行：新建/导入/AI 问知识（P2 自 show_fragment_panel_contents 抽出，纯搬家；搜索框留在主函数）。
    fn fragment_panel_actions(
        &mut self,
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
    ) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if crate::ui::chrome::panel_outlined_toolbar_button_with_icon_ex(
                ui,
                theme,
                crate::ui::icons::IconId::Plus,
                crate::i18n::tr(ui.ctx(), "New snippet", "新建片段"),
                true,
            )
            .clicked()
            {
                self.open_snippet_library_dialog();
            }
            if crate::ui::chrome::panel_outlined_toolbar_button_with_icon_ex(
                ui,
                theme,
                crate::ui::icons::IconId::Fragment,
                crate::i18n::tr(ui.ctx(), "Analytics", "分析"),
                true,
            )
            .clicked()
            {
                self.open_fragment_analytics_dialog();
            }
            if crate::ui::chrome::panel_outlined_toolbar_button_with_icon_ex(
                ui,
                theme,
                crate::ui::icons::IconId::Search,
                crate::i18n::tr(ui.ctx(), "Ask…", "问…"),
                true,
            )
            .clicked()
            {
                self.open_ask_knowledge_dialog();
            }
        });
        ui.add_space(theme.spacing_dock_control_gap());
    }

    /// scope 切换（个人/团队/市场）+ 团队信息与操作 + 市场分类/状态筛选（P2 抽出，纯搬家）。
    fn fragment_panel_scope_and_filters(
        &mut self,
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
    ) {
        if self.team_service.is_configured() && self.team_service.is_logged_in() {
            let ctx_scope = ui.ctx().clone();
            let personal_lbl = crate::i18n::tr(&ctx_scope, "Personal", "个人");
            let team_lbl = crate::i18n::tr(&ctx_scope, "Team", "团队");
            let market_lbl = crate::i18n::tr(&ctx_scope, "Market", "市场");
            let scope_key = match self.fragment_state.fragment_list_scope {
                FragmentListScope::Personal => "personal",
                FragmentListScope::Team => "team",
                FragmentListScope::Market => "market",
            };
            let scope_defs: [(&str, &str); 3] = [
                ("personal", personal_lbl),
                ("team", team_lbl),
                ("market", market_lbl),
            ];
            let chip_h = theme.size_panel_filter_chip_h();
            let chip_min = egui::vec2(theme.size_panel_header_btn_min_w(), chip_h);
            let row_w = ui.available_width().max(96.0);
            if let Some(picked) = crate::ui::chrome::segmented_control_row(
                ui,
                theme,
                &scope_defs,
                scope_key,
                Some(row_w),
            ) {
                self.fragment_state.fragment_list_scope = match picked.as_str() {
                    "team" => FragmentListScope::Team,
                    "market" => {
                        self.fragment_state.market_catalog_query_fingerprint = (
                            self.fragment_state.fragment_filter_category.clone(),
                            self.fragment_state.fragment_search_query.clone(),
                        );
                        self.start_market_catalog_refresh();
                        FragmentListScope::Market
                    }
                    _ => FragmentListScope::Personal,
                };
            } else if !theme.uses_modern_palette() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = theme.spacing_panel_gap();
                    for (key, label) in &scope_defs {
                        let selected = scope_key == *key;
                        if crate::ui::chrome::filter_chip_button(
                            ui, theme, label, selected, chip_min,
                        )
                        .clicked()
                        {
                            self.fragment_state.fragment_list_scope = match *key {
                                "team" => FragmentListScope::Team,
                                "market" => {
                                    self.fragment_state.market_catalog_query_fingerprint = (
                                        self.fragment_state.fragment_filter_category.clone(),
                                        self.fragment_state.fragment_search_query.clone(),
                                    );
                                    self.start_market_catalog_refresh();
                                    FragmentListScope::Market
                                }
                                _ => FragmentListScope::Personal,
                            };
                        }
                    }
                });
            }
            ui.add_space(theme.spacing_dock_control_gap());
        }

        if self.fragment_state.fragment_list_scope == FragmentListScope::Market {
            ui.horizontal(|ui| {
                if crate::ui::chrome::panel_action_icon_button(
                    ui,
                    theme,
                    crate::ui::icons::IconId::Refresh,
                    crate::i18n::tr(ui.ctx(), "Refresh market catalog", "刷新市场目录"),
                )
                .clicked()
                {
                    self.start_market_catalog_refresh();
                }
            });
            if self.fragment_state.market_catalog_refresh_rx.is_some() {
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ui.ctx(),
                        "Refreshing market catalog…",
                        "正在刷新市场目录…",
                    ))
                    .size(theme.font_size_caption())
                    .color(theme.text_tertiary()),
                );
            } else if let Some(err) = &self.fragment_state.market_catalog.last_error {
                let hint = if err.starts_with("catalog_not_deployed") {
                    crate::i18n::tr(
                        ui.ctx(),
                        "Market API not deployed on server; showing cached catalog.",
                        "服务端尚未部署市场接口，当前显示本地缓存。",
                    )
                    .to_string()
                } else {
                    err.clone()
                };
                ui.label(
                    egui::RichText::new(hint)
                        .size(theme.font_size_caption())
                        .color(theme.text_tertiary()),
                );
            } else if self.fragment_state.market_catalog.api_available {
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ui.ctx(),
                        "Synced from market catalog",
                        "已从市场目录同步",
                    ))
                    .size(theme.font_size_caption())
                    .color(theme.text_tertiary()),
                );
            }
            if self.fragment_state.market_catalog.has_more() {
                let loading =
                    self.fragment_state.market_catalog_refresh_rx.is_some() || self.fragment_state.market_catalog.loading_more;
                ui.horizontal(|ui| {
                    if crate::ui::chrome::panel_action_button_ex(
                        ui,
                        theme,
                        crate::i18n::tr(ui.ctx(), "Load more", "加载更多"),
                        !loading,
                    )
                    .clicked()
                    {
                        self.start_market_catalog_load_more();
                    }
                    if loading {
                        ui.spinner();
                    }
                });
            }
            ui.add_space(theme.spacing_dock_control_gap());
        }

        if self.fragment_state.fragment_list_scope == FragmentListScope::Team && self.team_service.is_logged_in() {
            let role = self.team_service.state.current_role();
            let role_name = self
                .team_service
                .state
                .current_membership()
                .map(|m| m.role.as_str())
                .unwrap_or("viewer");
            let role_lbl = format!("{}: {role_name}", crate::i18n::tr(ui.ctx(), "Role", "角色"),);
            ui.label(crate::ui::chrome::rich_caption(theme, &role_lbl).weak());
            if let Some(detail) = &self.team_service.current_team_detail {
                if !detail.description.is_empty() {
                    ui.label(crate::ui::chrome::rich_caption(theme, &detail.description).weak());
                }
            }
            let can_edit = role.can_edit();
            let can_delete = role.can_delete();
            ui.horizontal(|ui| {
                if can_edit
                    && crate::ui::chrome::panel_action_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Plus,
                        crate::i18n::tr(ui.ctx(), "New team snippet", "新建团队片段"),
                    )
                    .clicked()
                {
                    open_create_editor(&mut self.fragment_state.team_fragment_editor);
                }
                if can_edit
                    && self.fragment_state.team_fragment_selected_id.is_some()
                    && crate::ui::chrome::panel_action_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Fragment,
                        crate::i18n::tr(ui.ctx(), "Edit", "编辑"),
                    )
                    .clicked()
                {
                    if let Some(id) = self.fragment_state.team_fragment_selected_id.clone() {
                        if let Some(frag) = self.team_service.find_team_fragment(&id) {
                            open_edit_editor(
                                &mut self.fragment_state.team_fragment_editor,
                                &frag,
                                &self.fragment_state.fragment_shortcut_store,
                            );
                        }
                    }
                }
                if can_delete
                    && self.fragment_state.team_fragment_selected_id.is_some()
                    && crate::ui::chrome::panel_action_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Trash,
                        crate::i18n::tr(ui.ctx(), "Delete", "删除"),
                    )
                    .clicked()
                {
                    if let Some(id) = self.fragment_state.team_fragment_selected_id.take() {
                        match crate::core::team::delete_team_fragment_blocking(
                            &mut self.team_service,
                            &id,
                        ) {
                            Ok(()) => {
                                if self.fragment_state.fragment_shortcut_store.clear(&id) {
                                    let _ = self.fragment_state.fragment_shortcut_store.save();
                                }
                                self.audit_logger.record(
                                    AuditEvent::new(
                                        AuditCategory::Fragment,
                                        "fragment.delete",
                                        AuditOutcome::Success,
                                    )
                                    .with_resource(&id),
                                );
                                self.notify_auto(
                                    crate::i18n::tr(
                                        ui.ctx(),
                                        "Team snippet deleted",
                                        "已删除团队片段",
                                    )
                                    .to_string(),
                                );
                            }
                            Err(e) => self.notify_error(e),
                        }
                    }
                }
                let selected_locked = self
                    .fragment_state.team_fragment_selected_id
                    .as_deref()
                    .and_then(|id| self.team_service.find_team_fragment(id))
                    .map(|f| !f.locked_by.is_empty())
                    .unwrap_or(false);
                if can_edit
                    && self.fragment_state.team_fragment_selected_id.is_some()
                    && crate::ui::chrome::panel_action_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Key,
                        if selected_locked {
                            crate::i18n::tr(ui.ctx(), "Unlock", "解锁")
                        } else {
                            crate::i18n::tr(ui.ctx(), "Lock", "锁定")
                        },
                    )
                    .clicked()
                {
                    if let Some(id) = self.fragment_state.team_fragment_selected_id.clone() {
                        let res = if selected_locked {
                            crate::core::team::unlock_team_fragment_blocking(
                                &mut self.team_service,
                                &id,
                            )
                        } else {
                            crate::core::team::lock_team_fragment_blocking(
                                &mut self.team_service,
                                &id,
                            )
                        };
                        match res {
                            Ok(()) => {
                                self.notify_auto(
                                    if selected_locked {
                                        crate::i18n::tr(ui.ctx(), "Snippet unlocked", "已解锁片段")
                                    } else {
                                        crate::i18n::tr(ui.ctx(), "Snippet locked", "已锁定片段")
                                    }
                                    .to_string(),
                                );
                            }
                            Err(e) => self.notify_error(e),
                        }
                    }
                }
                if self.fragment_state.team_fragment_selected_id.is_some()
                    && crate::ui::chrome::panel_action_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Timer,
                        crate::i18n::tr(ui.ctx(), "Version history", "版本历史"),
                    )
                    .clicked()
                {
                    if let Some(id) = self.fragment_state.team_fragment_selected_id.clone() {
                        let title = self
                            .team_service
                            .find_team_fragment(&id)
                            .map(|f| f.title)
                            .unwrap_or_default();
                        open_versions(&mut self.fragment_state.team_fragment_versions, &id, &title);
                    }
                }
                if can_edit
                    && self.fragment_state.team_fragment_selected_id.is_some()
                    && crate::ui::chrome::panel_action_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Copy,
                        crate::i18n::tr(ui.ctx(), "Share", "分享"),
                    )
                    .clicked()
                {
                    if let Some(id) = self.fragment_state.team_fragment_selected_id.clone() {
                        let title = self
                            .team_service
                            .find_team_fragment(&id)
                            .map(|f| f.title)
                            .unwrap_or_default();
                        open_shares(&mut self.fragment_state.team_fragment_shares, &id, &title);
                    }
                }
                if can_delete
                    && crate::ui::chrome::panel_action_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Settings,
                        crate::i18n::tr(ui.ctx(), "Team settings", "团队设置"),
                    )
                    .clicked()
                {
                    open_team_settings(&mut self.team_settings_dialog);
                }
                if crate::ui::chrome::panel_action_icon_button(
                    ui,
                    theme,
                    crate::ui::icons::IconId::Cloud,
                    crate::i18n::tr(ui.ctx(), "Sync", "同步"),
                )
                .clicked()
                {
                    self.team_service.spawn_sync_current_team();
                }
            });
            ui.add_space(theme.spacing_dock_control_gap());
        }

        self.sync_market_catalog_query_fingerprint();

    }

    /// 命令片段列表滚动区（P2 抽出，纯搬家）。
    fn fragment_panel_list(
        &mut self,
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
        panel_w: f32,
    ) {
        let search_lower = self.fragment_state.fragment_search_query.to_lowercase();
        let search_ctx = ui.ctx().clone();
        let search_match = |f: &FragmentStats| {
            crate::i18n::fragment_matches_search(&search_ctx, f, &search_lower)
        };

        let source: Vec<FragmentStats> = match self.fragment_state.fragment_list_scope {
            FragmentListScope::Personal => self.fragment_state.fragment_manager.get_all().to_vec(),
            FragmentListScope::Team => self.team_service.team_fragments_as_stats(),
            FragmentListScope::Market => {
                if self.fragment_state.market_catalog_refresh_pending && self.fragment_state.market_catalog_refresh_rx.is_none() {
                    self.start_market_catalog_refresh();
                }
                let mut list = self.fragment_state.market_catalog.to_fragment_stats_list();
                if list.is_empty() {
                    list = self
                        .fragment_state.fragment_manager
                        .get_all()
                        .iter()
                        .filter(|f| f.tags.iter().any(|t| t.eq_ignore_ascii_case("market")))
                        .cloned()
                        .collect();
                }
                list
            }
        };

        // §5.3：分类筛选 + 右侧排序；空的 Docker/K8s 标签不显示。
        let ctx_owned = ui.ctx().clone();
        let has_docker = source.iter().any(|f| f.category == "Docker");
        let has_k8s = source.iter().any(|f| f.category == "K8s");
        if (self.fragment_state.fragment_filter_category == "Docker" && !has_docker)
            || (self.fragment_state.fragment_filter_category == "K8s" && !has_k8s)
        {
            self.fragment_state.fragment_filter_category = "all".into();
        }
        let mut chip_owned: Vec<(String, String)> = Vec::with_capacity(4);
        chip_owned.push((
            "frequent".into(),
            crate::i18n::tr(&ctx_owned, "Pinned", "常用").to_string(),
        ));
        if has_docker {
            chip_owned.push(("Docker".into(), "Docker".into()));
        }
        if has_k8s {
            chip_owned.push(("K8s".into(), "K8s".into()));
        }
        chip_owned.push((
            "all".into(),
            crate::i18n::tr(&ctx_owned, "All", "全部").to_string(),
        ));
        let chip_defs: Vec<(&str, &str)> = chip_owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let sort_lbl = crate::i18n::fragment_sort_chip_short(&ctx_owned, self.fragment_state.fragment_sort_by);
        let sort_hover = crate::i18n::filter_sort_cycle_hint_fragments(&ctx_owned);
        let chip_row = crate::ui::chrome::filter_chip_row_with_sort(
            ui,
            theme,
            &chip_defs,
            self.fragment_state.fragment_filter_category.as_str(),
            crate::ui::icons::fragment_sort_icon(self.fragment_state.fragment_sort_by),
            sort_lbl,
            sort_hover,
        );
        if let Some(picked) = chip_row.picked {
            self.fragment_state.fragment_filter_category = picked;
        }
        if chip_row.cycle_sort {
            self.fragment_state.fragment_sort_by = match self.fragment_state.fragment_sort_by {
                SortBy::UsageCount => SortBy::SuccessRate,
                SortBy::SuccessRate => SortBy::LastUsed,
                SortBy::LastUsed => SortBy::Name,
                SortBy::Name => SortBy::UsageCount,
            };
        }

        // Status filter chip row (Team scope only)
        if self.fragment_state.fragment_list_scope == FragmentListScope::Team {
            let ctx_owned2 = ui.ctx().clone();
            let status_chips: [(&str, &str); 4] = [
                ("all", crate::i18n::tr(&ctx_owned2, "All", "全部")),
                (
                    "published",
                    crate::i18n::tr(&ctx_owned2, "Published", "已发布"),
                ),
                ("draft", crate::i18n::tr(&ctx_owned2, "Draft", "草稿")),
                (
                    "archived",
                    crate::i18n::tr(&ctx_owned2, "Archived", "已归档"),
                ),
            ];
            let status_row = crate::ui::chrome::segmented_control_row(
                ui,
                theme,
                &status_chips,
                self.fragment_state.fragment_filter_status.as_str(),
                Some(panel_w),
            );
            if let Some(picked) = status_row {
                self.fragment_state.fragment_filter_status = picked;
            }
        }
        ui.add_space(theme.spacing_dock_control_gap());

        let mut work: Vec<FragmentStats> =
            source.iter().filter(|f| search_match(f)).cloned().collect();

        match self.fragment_state.fragment_filter_category.as_str() {
            "Docker" => work.retain(|f| f.category == "Docker"),
            "K8s" => work.retain(|f| f.category == "K8s"),
            "frequent" => {
                work.retain(|f| f.usage_count > 0);
                if work.is_empty() {
                    work = source.iter().filter(|f| search_match(f)).cloned().collect();
                }
                // Same rule as the default list: archived items stay last.
                crate::core::sort_fragments_with_archived_last(
                    &mut work,
                    crate::core::SortBy::UsageCount,
                );
            }
            _ => {
                // §5.3：已归档片段恒置底（稳定排序，不影响组内相对次序）。
                crate::core::sort_fragments_with_archived_last(&mut work, self.fragment_state.fragment_sort_by);
            }
        }

        // Status filter (Team scope only)
        match self.fragment_state.fragment_filter_status.as_str() {
            "published" | "draft" | "archived" => {
                let s = self.fragment_state.fragment_filter_status.clone();
                work.retain(|f| f.source_status == s);
            }
            _ => {}
        }
        let is_team_scope = self.fragment_state.fragment_list_scope == FragmentListScope::Team;
        let is_market_scope = self.fragment_state.fragment_list_scope == FragmentListScope::Market;
        let prev_extreme = ui.visuals().extreme_bg_color;
        ui.visuals_mut().extreme_bg_color = theme.color_scroll_extreme_bg();
        let scroll_h = ui.available_height().max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("mistterm_fragment_list_scroll")
            .auto_shrink([false, false])
            .max_height(scroll_h)
            .scroll_bar_visibility(egui::containers::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.set_max_width(panel_w);
                if work.is_empty() {
                    let cat = self.fragment_state.fragment_filter_category.as_str();
                    let empty = if source.is_empty() {
                        crate::i18n::tr(
                            ui.ctx(),
                            "No snippets yet. Tap New above, or open Snippet Library to add one.",
                            "还没有片段。点上方「新建」，或打开命令片段库添加。",
                        )
                    } else if cat == "Docker" || cat == "K8s" {
                        crate::i18n::tr(
                            ui.ctx(),
                            "No snippets yet — tap New to add one.",
                            "暂无片段，点击添加",
                        )
                    } else {
                        crate::i18n::tr(
                            ui.ctx(),
                            "No snippets match these filters. Change filters/search, or tap New.",
                            "没有符合当前筛选的片段。可换分类/搜索，或点「新建」。",
                        )
                    };
                    ui.label(
                        egui::RichText::new(empty)
                            .size(theme.font_size_caption())
                            .color(theme.text_tertiary()),
                    );
                }
                for frag in &work {
                    let stats_line = format_fragment_stats_line(ui.ctx(), frag);
                    let display_title = crate::i18n::fragment_display_title(ui.ctx(), frag);
                    let tag_label = frag.tags.first().cloned().unwrap_or_else(|| {
                        crate::i18n::fragment_display_category(ui.ctx(), frag)
                    });
                    let status_badge = if is_team_scope && frag.source_status != "published" {
                        Some(frag.source_status.as_str())
                    } else {
                        None
                    };
                    let row_resp = crate::ui::chrome::fragment_list_row(
                        ui,
                        theme,
                        crate::ui::chrome::FragmentListRow {
                            title: &display_title,
                            command: &frag.command,
                            stats_line: &stats_line,
                            tag_label: &tag_label,
                            status_label: status_badge,
                        },
                    );
                    let selected =
                        self.fragment_state.team_fragment_selected_id.as_deref() == Some(frag.id.as_str());
                    if is_team_scope && selected {
                        ui.painter().rect_stroke(
                            row_resp.row.rect,
                            theme.radius_card(),
                            egui::Stroke::new(1.5, theme.accent_color()),
                            egui::StrokeKind::Inside,
                        );
                    }
                    match fragment_list_row_click_action(
                        self.fragment_state.fragment_list_scope,
                        row_resp.row.clicked(),
                    ) {
                        Some(FragmentListRowClickAction::Insert) => {
                            self.begin_fragment_insert(ui.ctx(), frag, false);
                        }
                        Some(FragmentListRowClickAction::SelectTeam) => {
                            self.fragment_state.team_fragment_selected_id = Some(frag.id.clone());
                        }
                        None => {}
                    }
                    if is_market_scope {
                        let frag_clone = frag.clone();
                        row_resp.row.context_menu(|ui| {
                            crate::ui::chrome::apply_context_menu_style(ui, theme);
                            if crate::ui::chrome::popup_menu_button(
                                ui,
                                theme,
                                crate::i18n::tr(
                                    ui.ctx(),
                                    "Add to personal library",
                                    "添加到个人库",
                                ),
                            )
                            .clicked()
                            {
                                if let Some(item) = self.market_item_for_stats(&frag_clone) {
                                    self.install_market_fragment(ui.ctx(), &item);
                                }
                            }
                        });
                    }
                    ui.add_space(theme.spacing_list_item_gap());
                }
            });
        ui.visuals_mut().extreme_bg_color = prev_extreme;
    }



    fn resolve_fragment_stats_by_id(&self, id: &str) -> Option<FragmentStats> {
        if let Some(f) = self.fragment_state.fragment_manager.get_by_id(id) {
            return Some(f.clone());
        }
        if let Some(tf) = self.team_service.find_team_fragment(id) {
            let team_name = self.team_service.current_team_name();
            return Some(tf.to_fragment_stats(&team_name));
        }
        None
    }

    /// 匹配并消费一条片段快捷键；命中时返回 fragment id。
    fn poll_fragment_shortcut(&mut self, ctx: &egui::Context) -> Option<String> {
        let mut matched: Option<(String, String)> = None; // (fragment_id, key_name)
        ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = ev
                {
                    let name = format!("{:?}", key);
                    if let Some(fid) = self.fragment_state.fragment_shortcut_store.find_matching_fragment_id(
                        &name,
                        modifiers.ctrl,
                        modifiers.shift,
                        modifiers.alt,
                        modifiers.command || modifiers.mac_cmd,
                    ) {
                        matched = Some((fid, name));
                        break;
                    }
                }
            }
        });
        let Some((fid, key_name)) = matched else {
            return None;
        };
        // 吞掉该键，避免再进终端 PTY
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key {
                        key,
                        pressed: true,
                        ..
                    } if format!("{:?}", key) == key_name
                )
            });
            // ⌘⇧C/X/V、Ctrl+Shift+X 等片段快捷键：egui-winit 同帧还会发 Copy/Cut/Paste，
            // 一并吞掉，免得被 IME 框或刚打开的变量窗口当成复制/粘贴。
            crate::ui::terminal_keys::drop_clipboard_events(i);
        });
        Some(fid)
    }

    /// 从右侧片段列表点击：支持片段库定义的变量、命令里的 `<占位符>`，以及会话字段替换。
    /// `insert_only`：「用到终端」只放进输入行不执行；否则点片段就执行(都先过命令审计)。
    fn begin_fragment_insert(
        &mut self,
        egui_ctx: &egui::Context,
        fragment: &FragmentStats,
        insert_only: bool,
    ) {
        self.fragment_state.fragment_insert_only = insert_only;
        if self.active_tab.is_none() {
            self.notify_auto(
                crate::i18n::tr(egui_ctx, "Open a terminal tab first", "请先打开终端标签")
                    .to_string(),
            );
            return;
        }
        self.audit_logger.record(
            AuditEvent::new(
                AuditCategory::Fragment,
                "fragment.insert",
                AuditOutcome::Success,
            )
            .with_resource(&fragment.id)
            .with_detail(serde_json::json!({ "title": fragment.title })),
        );

        if fragment.has_variables() {
            self.fragment_state.variable_dialog.open = true;
            self.fragment_state.variable_dialog.fragment_id = Some(fragment.id.clone());
            self.fragment_state.variable_dialog.fragment_title =
                crate::i18n::fragment_display_title(egui_ctx, fragment);
            self.fragment_state.variable_dialog.values = fragment.variable_defaults();
            self.fragment_state.variable_dialog.command_edit =
                self.build_fragment_command_preview(fragment, &self.fragment_state.variable_dialog.values);
            self.fragment_state.variable_dialog.paste_after_fill = true;
            self.fragment_state.variable_dialog.focus_first_input = true;
            self.fragment_state.variable_dialog.last_finalize_error = None;
            return;
        }

        let session = self
            .selected_session_id
            .as_deref()
            .and_then(|sid| self.session_manager.get_session(sid));
        let rhai_ctx = merge_rhai_context(session, &HashMap::new());
        let after_rhai = match expand_rhai_blocks(&fragment.command, &rhai_ctx) {
            Ok(s) => s,
            Err(e) => {
                self.notify_error(crate::i18n::localize_fragment_expr_error(
                    crate::i18n::language(egui_ctx),
                    &e,
                ));
                return;
            }
        };
        let expanded =
            expand_command_template(&after_rhai, session, &std::collections::HashMap::new());

        let needs_user = placeholders_needing_user(&expanded);

        if needs_user.is_empty() {
            self.insert_expanded_fragment_with_stats(egui_ctx, &fragment.id, &expanded);
        } else {
            self.fragment_state.pending_fragment_id = Some(fragment.id.clone());
            self.fragment_state.pending_fragment_name =
                crate::i18n::fragment_display_title(egui_ctx, fragment);
            self.fragment_state.pending_fragment_command = expanded;
            self.fragment_state.pending_fragment_vars =
                needs_user.into_iter().map(|k| (k, String::new())).collect();
            self.sync_pending_fragment_command_edit();
            self.fragment_state.fragment_vars_completion = FragmentVarsCompletion::PasteInsertStats;
            // #493：弹窗刚打开即聚焦第一个变量输入框（与 #488 / #491 一致）。
            self.fragment_state.pending_fragment_vars_focus_first = true;
            self.fragment_state.show_fragment_vars_dialog = true;
        }
    }

    /// 在指定标签页插入片段文本：`record_execution` 记统计，`pending_fragment_insert` 处理连接中空终端。
    fn insert_fragment_at_tab_index(
        &mut self,
        ctx: &egui::Context,
        tab_idx: usize,
        fragment_id: Option<&str>,
        command: &str,
    ) {
        let Some(tab) = self.tabs.get_mut(tab_idx) else {
            self.notify_auto(
                crate::i18n::tr(ctx, "Tab index out of range", "标签页不存在").to_string(),
            );
            return;
        };
        let start = std::time::Instant::now();
        let Some(pane) = tab.active_pane_mut() else {
            return;
        };
        let insert_only = self.fragment_state.fragment_insert_only;
        let connecting = pane.terminal.is_connecting();
        // 片段也先过命令审计：拦截 / 确认和从命令库执行一样；「用到终端」通过后只放进输入行。
        if pane.terminal.is_connected() {
            if insert_only && TerminalView::is_multiline_command(command) {
                self.notify_multiline_not_inserted(ctx, command);
                return;
            }
            match self.audited_command_at(ctx, tab_idx, None, command, insert_only) {
                CommandSendResult::Sent => {
                    // 只放进输入行时还没执行，不算一次成功执行。
                    if !insert_only {
                        let dur_ms = start.elapsed().as_millis().max(1) as u64;
                        if let Some(fid) = fragment_id {
                            self.record_fragment_execution(fid, true, dur_ms);
                        }
                    }
                    if insert_only {
                        self.notify_auto(inserted_command_status_message(ctx, command));
                    } else {
                        self.notify_auto(terminal_command_status_message(ctx, command));
                    }
                }
                CommandSendResult::Blocked(_) | CommandSendResult::NeedsConfirm { .. } => {}
                CommandSendResult::NotConnected => {}
            }
            return;
        }
        if connecting {
            self.fragment_state.pending_fragment_insert = Some((
                tab_idx,
                fragment_id.map(|id| id.to_string()),
                command.to_string(),
            ));
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Connecting… fragment will insert when the session is ready",
                    "连接建立中，片段将在连接成功后自动插入",
                )
                .to_string(),
            );
        } else {
            let dur_ms = start.elapsed().as_millis().max(1) as u64;
            if let Some(fid) = fragment_id {
                self.record_fragment_execution(fid, false, dur_ms);
            }
            self.notify_error(format!(
                "{} {}",
                crate::i18n::tr(ctx, "Insert failed:", "插入失败："),
                localize_terminal_insert_fragment_error(
                    ctx,
                    TerminalView::ERR_FRAGMENT_NOT_CONNECTED
                )
            ));
        }
    }

    fn try_flush_pending_fragment_insert(&mut self, ctx: &egui::Context) {
        let Some((idx, fid_opt, cmd)) = self.fragment_state.pending_fragment_insert.take() else {
            return;
        };
        let Some(tab) = self.tabs.get(idx) else {
            return;
        };
        if !tab
            .active_terminal()
            .map(|t| t.is_connected())
            .unwrap_or(false)
        {
            self.fragment_state.pending_fragment_insert = Some((idx, fid_opt, cmd));
            return;
        }
        self.insert_fragment_at_tab_index(ctx, idx, fid_opt.as_deref(), &cmd);
    }

    fn insert_expanded_fragment_with_stats(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        expanded: &str,
    ) {
        let Some(idx) = self.active_tab else {
            self.notify_auto(
                crate::i18n::tr(ctx, "Open a terminal tab first", "请先打开终端标签").to_string(),
            );
            return;
        };
        self.insert_fragment_at_tab_index(ctx, idx, Some(id), expanded);
    }

    /// 左侧 Activity Rail(全平台统一导航)。隐藏时改画左缘窄恢复条。
    pub(crate) fn show_activity_rail(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
    ) {
        if self.activity_rail_collapsed {
            self.show_activity_rail_reveal_strip(ctx, ui, theme);
            return;
        }
        let rail_w = theme.activity_rail_width();
        let menu = crate::i18n::menu::labels(crate::i18n::language(ctx));
        let tip = |label: &str, accel: Option<String>| -> String {
            match accel {
                Some(a) => format!("{label} · {a}"),
                None => label.to_string(),
            }
        };
        egui::Panel::left("activity_rail")
            .exact_size(rail_w)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme.chrome_bar_fill())
                    .stroke(egui::Stroke::NONE),
            )
            .show(ui, |ui| {
                let full = ui.max_rect();
                ui.painter().rect_filled(full, 0.0, theme.chrome_bar_fill());
                ui.painter().vline(
                    full.max.x - 0.5,
                    full.y_range(),
                    egui::Stroke::new(1.0, theme.border_divider_color()),
                );
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    ui.spacing_mut().item_spacing.y = 6.0;
                    // 高亮与「当前激活 dock」一对一：右侧任一面板打开时，连接不抢蓝。
                    let right_dock_open = self.fragment_state.show_fragment_panel
                        || self.show_sftp_panel
                        || self.show_port_forward_panel
                        || self.show_monitor_panel
                        || self.show_ai_panel
                        || self.credential_panel.open
                        || self.cloud_sync_panel.open;
                    let connections_selected = !self.sidebar_collapsed && !right_dock_open;
                    if crate::ui::chrome::activity_rail_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Server,
                        connections_selected,
                        &tip(menu.connections, None),
                        crate::i18n::tr(ctx, "Hosts", "连接"),
                    )
                    .clicked()
                    {
                        if right_dock_open {
                            self.close_all_right_dock_panels();
                            self.sidebar_collapsed = false;
                            self.sidebar_user_dismissed_responsive = false;
                        } else {
                            self.sidebar_collapsed = !self.sidebar_collapsed;
                            self.sidebar_user_dismissed_responsive = self.sidebar_collapsed;
                        }
                    }

                    if crate::ui::chrome::activity_rail_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Fragment,
                        self.fragment_state.show_fragment_panel,
                        &tip(menu.fragment_panel, None),
                        crate::i18n::tr(ctx, "Snips", "片段"),
                    )
                    .clicked()
                    {
                        self.toggle_fragment_sidebar(ctx);
                    }
                    if crate::ui::chrome::activity_rail_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Folder,
                        self.show_sftp_panel,
                        &tip(menu.sftp_panel, None),
                        crate::i18n::tr(ctx, "Files", "文件"),
                    )
                    .clicked()
                    {
                        self.toggle_sftp_panel(ctx);
                    }
                    if crate::ui::chrome::activity_rail_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Network,
                        self.show_port_forward_panel,
                        &tip(menu.port_forward_panel, None),
                        crate::i18n::tr(ctx, "Ports", "转发"),
                    )
                    .clicked()
                    {
                        self.toggle_port_forward_panel(ctx);
                    }
                    let monitor_badge = {
                        let n = self.monitor_panel.current_alert_count();
                        if n > 0 {
                            Some(n)
                        } else {
                            None
                        }
                    };
                    if crate::ui::chrome::activity_rail_button_with_badge(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Monitor,
                        self.show_monitor_panel,
                        &tip(menu.monitor_panel, None),
                        crate::i18n::tr(ctx, "Mon", "监控"),
                        monitor_badge,
                    )
                    .clicked()
                    {
                        self.toggle_monitor_panel(ctx);
                    }
                    if crate::ui::chrome::activity_rail_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Api,
                        self.show_ai_panel,
                        &tip(menu.ai_panel, Some(crate::platform::accel_shift("I"))),
                        crate::i18n::tr(ctx, "AI", "助手"),
                    )
                    .clicked()
                    {
                        self.toggle_ai_panel(ctx);
                    }

                    // #310：用弹性空白把设置齿轮钉在活动栏底部，避免 bottom_up 可点区被吃光。
                    let settings_block = theme.size_activity_rail_btn() + 14.0 + 10.0;
                    let gap = (ui.available_height() - settings_block).max(6.0);
                    ui.add_space(gap);
                    if crate::ui::chrome::activity_rail_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Settings,
                        self.dialog_flags.preferences,
                        &tip(
                            menu.preferences,
                            Some(crate::platform::accel_literal(",")),
                        ),
                        crate::i18n::tr(ctx, "Prefs", "设置"),
                    )
                    .clicked()
                    {
                        if self.dialog_flags.preferences {
                            self.dialog_flags.preferences = false;
                        } else {
                            self.open_preferences_dialog();
                        }
                        ctx.request_repaint();
                    }
                });
            });
    }

    /// Rail 完全隐藏时的左缘窄条(跨平台可视恢复入口；与菜单 / ⌘·Ctrl+B 并存)。
    pub(crate) fn show_activity_rail_reveal_strip(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        theme: &crate::ui::theme::Theme,
    ) {
        let strip_w = theme.activity_rail_collapsed_strip_width();
        let tip = format!(
            "{} · {}",
            crate::i18n::menu::labels(crate::i18n::language(ctx)).show_activity_rail,
            crate::platform::accel("B"),
        );
        egui::Panel::left("activity_rail_reveal")
            .exact_size(strip_w)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme.chrome_bar_fill())
                    .stroke(egui::Stroke::NONE),
            )
            .show(ui, |ui| {
                if crate::ui::chrome::activity_rail_reveal_strip(ui, theme, &tip).clicked() {
                    self.activity_rail_collapsed = false;
                }
            });
    }

    #[cfg(target_os = "macos")]
    fn poll_native_menu_bar(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.native_menu.is_none() {
            let names: Vec<String> = self
                .theme_manager
                .list_themes()
                .iter()
                .map(|t| crate::i18n::theme_display_name(ctx, &t.name).into_owned())
                .collect();
            let stored: Vec<String> = self
                .theme_manager
                .list_themes()
                .iter()
                .map(|t| t.name.clone())
                .collect();
            self.native_menu = crate::platform::macos_menu::NativeAppMenu::install(
                &names,
                &stored,
                self.app_settings.ui_language,
            )
            .ok();
        }
        // #519：NSMenu 的 keyEquivalent 在窗口层就被 AppKit 匹配，⌘⌥T 到不了 egui，
        // 所以「这一帧 egui 会不会自己处理它」必须同步给原生菜单，否则弹窗里按 ⌘⌥T
        // 仍会开出一个本机终端。判据与自绘菜单分支共用同一个函数，避免三端分叉。
        let local_shell_shortcut_armed =
            crate::ui::keyboard_shortcuts::local_shell_shortcut_armed(
                self.global_shortcuts_blocked(),
                self.active_terminal_has_keyboard_focus(),
                ctx.egui_wants_keyboard_input(),
            );
        let fragment_shortcuts_armed = self.app_global_shortcuts_enabled()
            && !self.fragment_state.fragment_library.open
            && !self.fragment_state.send_sequence_dialog.open
            && !self.rule_manager_dialog.open
            && !self.fragment_state.team_fragment_editor.open
            && !self.fragment_state.team_fragment_editor.capturing_shortcut;
        let drained = if let Some(menu) = &mut self.native_menu {
            menu.sync(
                ctx,
                self.app_settings.ui_language,
                self.ssh_config_path.exists()
                    && crate::modules::session_import::SessionImportModule::import_enabled(&self.module_registry),
                crate::modules::session_import::SessionImportModule::import_enabled(&self.module_registry),
                self.sidebar_collapsed,
                self.activity_rail_collapsed,
                ctx.input(|i| i.viewport().maximized.unwrap_or(false)),
                self.show_sftp_panel,
                self.fragment_state.show_fragment_panel,
                self.show_monitor_panel,
                self.theme_manager.current,
                local_shell_shortcut_armed,
            );
            menu.sync_fragment_shortcuts(
                fragment_shortcuts_armed,
                &self.fragment_state.fragment_shortcut_store,
            );
            Some(menu.drain_events())
        } else {
            None
        };
        if let Some(events) = drained {
            for action in events.actions {
                self.handle_mac_menu_action(action, ctx, frame);
            }
            for fid in events.fragment_ids {
                if let Some(frag) = self.resolve_fragment_stats_by_id(&fid) {
                    self.begin_fragment_insert(ctx, &frag, false);
                } else if self.fragment_state.fragment_shortcut_store.clear(&fid) {
                    let _ = self.fragment_state.fragment_shortcut_store.save();
                }
            }
        }
        // 系统会反复把首项改回可执行文件名 mistterm，每帧纠正为 MistTerm
        crate::platform::fix_menu_bar_application_title();
    }

    // macOS Option-as-Alt（#207）：eframe 0.37 下扩展挂不上 egui ViewportBuilder，
    // 首帧经 `frame.winit_window()` 拿到 winit 窗口后调 `set_option_as_alt(Both)`。
    // 效果同 0.23 时代 `with_option_as_alt(OptionAsAlt::Both)`：Option 键入终端可编 Meta（ESC 前缀）。
    #[cfg(target_os = "macos")]
    fn apply_macos_option_as_alt_once(&mut self, frame: &mut eframe::Frame) {
        use std::sync::atomic::{AtomicBool, Ordering};
        static DONE: AtomicBool = AtomicBool::new(false);
        if DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(window) = frame.winit_window() {
            use winit::platform::macos::WindowExtMacOS;
            window.set_option_as_alt(crate::platform::OptionAsAlt::Both);
            log::debug!("macOS OptionAsAlt::Both applied on first frame");
        } else {
            // 首帧拿不到窗口（理论上不应发生）：复位标记，下一帧重试。
            DONE.store(false, Ordering::SeqCst);
        }
    }

    #[cfg(target_os = "macos")]
    fn handle_mac_menu_action(
        &mut self,
        action: crate::platform::macos_menu::MacMenuAction,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
    ) {
        use crate::platform::macos_menu::MacMenuAction;
        match action {
            MacMenuAction::ImportSsh => self.open_ssh_import_dialog(ctx),
            MacMenuAction::ImportForeign => self.open_foreign_import_dialog(),
            MacMenuAction::NewSession => self.dialog_flags.new_session = true,
            MacMenuAction::NewTab => self.open_new_tab_from_selection(ctx),
            MacMenuAction::LocalShell => self.open_local_shell_tab(ctx),
            MacMenuAction::SplitHorizontal => {
                if let Some(idx) = self.active_tab {
                    self.split_tab_at(ctx, idx, crate::ui::tab_pane::TabLayout::SplitHorizontal);
                }
            }
            MacMenuAction::SplitVertical => {
                if let Some(idx) = self.active_tab {
                    self.split_tab_at(ctx, idx, crate::ui::tab_pane::TabLayout::SplitVertical);
                }
            }
            MacMenuAction::MergeSplit => self.merge_active_split(ctx),
            MacMenuAction::ToggleBroadcast => self.toggle_broadcast_input(ctx),
            MacMenuAction::Preferences => self.open_preferences_dialog(),
            MacMenuAction::CloseTab => self.request_close_active_tab(),
            MacMenuAction::DisconnectSsh => self.disconnect_ssh_keep_buffer_active(ctx),
            MacMenuAction::ReconnectTab => self.reconnect_active_tab(ctx),
            MacMenuAction::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            MacMenuAction::CopyTerminal => self.menu_copy_for_context(ctx),
            MacMenuAction::PasteToTerminal => self.menu_paste_for_context(ctx),
            MacMenuAction::SelectAllTerminal => self.menu_select_all_for_context(ctx),
            MacMenuAction::ToggleSidebar => {
                self.sidebar_collapsed = !self.sidebar_collapsed;
                if self.sidebar_collapsed {
                    self.sidebar_user_dismissed_responsive = true;
                } else {
                    self.sidebar_user_dismissed_responsive = false;
                }
            }
            MacMenuAction::ToggleActivityRail => self.toggle_activity_rail(),
            MacMenuAction::ToggleMaximize => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!ctx.input(|i| i.viewport().maximized.unwrap_or(false))));
            }
            MacMenuAction::TerminalSearch => self.toggle_terminal_search(),
            MacMenuAction::ToggleSftp => self.toggle_sftp_panel(ctx),
            MacMenuAction::ToggleFragmentSidebar => self.toggle_fragment_sidebar(ctx),
            MacMenuAction::ToggleMonitorPanel => self.toggle_monitor_panel(ctx),
            MacMenuAction::CommandHistory => self.menu_open_command_history(ctx),
            MacMenuAction::PasteHistory => self.menu_open_paste_history(ctx),
            MacMenuAction::BatchExec => self.menu_open_batch_exec(ctx),
            MacMenuAction::SessionLogBrowser => self.menu_open_session_log_browser(ctx),
            MacMenuAction::Theme(i) => {
                if i < self.theme_manager.list_themes().len() {
                    self.theme_manager.set_theme_index(i);
                    self.theme_manager.save();
                    self.invalidate_terminals_after_theme_change(ctx);
                }
            }
            MacMenuAction::FragmentLibrary => self.open_snippet_library_dialog(),
            MacMenuAction::SendSequences => {
                self.fragment_state.send_sequence_dialog.open_manager(&self.fragment_state.send_sequences);
            }
            MacMenuAction::RuleManager => {
                self.open_rule_manager_dialog();
            }
            MacMenuAction::QuickFragmentSelector => self.fragment_state.quick_selector.open = true,
            MacMenuAction::CredentialPanel => {
                if self.ensure_right_dock_allowed_or_warn(ctx) {
                    self.open_right_dock_panel(ActiveRightDock::Credential);
                }
            }
            MacMenuAction::TeamAccount => {
                self.open_preferences_team_sync(ctx);
            }
            MacMenuAction::TeamMembers => {
                self.team_members_dialog.open(&mut self.team_service);
            }
            MacMenuAction::CloudSync => {
                self.open_cloud_sync_panel(ctx);
            }
            MacMenuAction::HelpUserGuide => {
                self.help_docs_dialog.open_page(HelpPage::QuickStart);
            }
            MacMenuAction::HelpOnlineDocs => {
                if !crate::platform::open_url(crate::platform::DOCS_INDEX_URL) {
                    self.notify_auto(
                        crate::i18n::tr(ctx, "Failed to open browser", "无法打开浏览器")
                            .to_string(),
                    );
                }
            }
            MacMenuAction::HelpShortcuts => {
                self.help_docs_dialog.open_page(HelpPage::Shortcuts);
            }
            MacMenuAction::AskKnowledge => {
                self.open_ask_knowledge_dialog();
            }
            MacMenuAction::AuditTimeline => {
                self.open_audit_timeline_dialog();
            }
            MacMenuAction::InstallAuditAgent => {
                self.open_agent_install_dialog();
            }
            MacMenuAction::HelpReportIssue => {
                self.open_report_issue(ctx);
            }
            MacMenuAction::OpenCrashReports => self.open_crash_report_folder(ctx),
            MacMenuAction::OpenHangReports => self.open_hang_report_folder(ctx),
            MacMenuAction::About => self.dialog_flags.about = true,
            MacMenuAction::CheckForUpdates => self.update_check_now(ctx),
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn uses_native_menu_bar(&self) -> bool {
        self.native_menu.is_some()
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn uses_native_menu_bar(&self) -> bool {
        false
    }

    fn apply_credential_to_new_session_form(&mut self, ctx: &egui::Context, c: Credential) {
        self.audit_logger.record(
            AuditEvent::new(
                AuditCategory::Credential,
                "credential.use_for_connect",
                AuditOutcome::Success,
            )
            .with_resource(&c.id)
            .with_host(&c.host),
        );
        self.dialog_flags.new_session = true;
        self.new_session_form.name = if c.name.is_empty() {
            c.host.clone()
        } else {
            c.name.clone()
        };
        self.new_session_form.host = c.host.clone();
        self.new_session_form.port = c.port.max(1);
        self.new_session_form.port_str = self.new_session_form.port.to_string();
        self.new_session_form.username = c.username.clone();
        self.new_session_form.vault = VaultSecretForm::from_backend(
            &c.secret_backend,
            &self.app_settings.vault.default_mount,
        );
        match c.auth {
            CredentialAuthKind::Password | CredentialAuthKind::Token => {
                self.new_session_form.password = if c.secret_backend.is_vault() {
                    String::new()
                } else {
                    c.secret.clone()
                };
                self.new_session_form.private_key_path.clear();
            }
            CredentialAuthKind::SshKey => {
                self.new_session_form.password.clear();
                if c.secret.contains("BEGIN") {
                    self.new_session_form.private_key_path.clear();
                } else {
                    self.new_session_form.private_key_path = c.secret.clone();
                }
            }
        }
        self.notify_auto(
            crate::i18n::tr(
                ctx,
                "Credential prefilled into new session — review before connecting.",
                "已从凭证填入新建会话（请检查后连接）",
            )
            .to_string(),
        );
    }
}

/// 请求一次真正的 Full 绘制，而不是只排队 egui 逻辑。
///
/// `ctx.request_repaint()` 只会发出 `UserEvent::RequestRepaint`。那条路径不能
/// 单独依赖：合成器扣住 `RedrawRequested`（Wayland 在已发出 frame callback
/// 时不会再派发重绘）后，若 UserEvent 被当成 outdated 丢掉，或
/// `request_repaint_after(16ms)` 因 delay 已是 0 而被 egui 合并掉，事件循环会
/// 落到 `ControlFlow::Wait` 一直睡到按键。`Window::request_redraw()` 本身也
/// 不会给 eframe 武装 `WaitUntil`。
///
/// vendor/eframe 现在根据本轮 `repaint_delay` / `has_requested_repaint` 同步
/// 返回 `EventResult::RepaintAt`，给可见窗口武装 16ms `WaitUntil`；到期仍未
/// 收到 `RedrawRequested` 则直接走 Full。这里仍然：`request_repaint` 把
/// delay 置零（这样 pass 结果一定带上立即重绘），native `request_redraw`，
/// 以及 `RequestPaintWhileHidden`。`request_repaint_after(16ms)` 紧跟在
/// `request_repaint()` 之后通常不会再发 UserEvent，真正的 16ms 定时器在 eframe。
fn request_full_paint(ctx: &egui::Context, frame: &eframe::Frame) {
    ctx.request_repaint();
    ctx.request_repaint_after(std::time::Duration::from_millis(16));
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(window) = frame.winit_window() {
        window.request_redraw();
    }
}

impl eframe::App for MistTermApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let p = MistTermUiPersist {
            sidebar_width: self.sidebar_width,
            sidebar_collapsed: self.sidebar_collapsed,
            sidebar_user_dismissed_responsive: self.sidebar_user_dismissed_responsive,
            auto_reconnect_enabled: self.auto_reconnect_enabled,
            terminal_font_preset: self.terminal_font_preset,
            terminal_font_family: self.terminal_font_family.clone(),
            terminal_font_size: self.terminal_font_size,
            session_sort_by: self.session_sort_by,
            session_log_enabled: self.session_log_enabled,
            default_keepalive_enabled: self.default_keepalive_enabled,
            default_keepalive_interval_secs: self.default_keepalive_interval_secs,
            default_keepalive_count_max: self.default_keepalive_count_max,
            session_log_retention_days: self.session_log_settings.retention_days,
            session_log_include_ansi: self.session_log_settings.include_ansi,
            ssh_import_banner_dismissed: self.ssh_import_banner_dismissed,
            activity_rail_collapsed: self.activity_rail_collapsed,
            connection_list_opened_once: self.connection_list_opened_once,
        };
        eframe::set_value(storage, MISTTERM_UI_STORAGE_KEY, &p);
        let _ = self.command_history.save();
        let _ = self.fragment_state.paste_history.flush_blocking();
        if let Err(e) = self.fragment_state.send_sequences.save() {
            log::warn!("send sequences save: {e}");
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // save() 已落盘。若后续 wgpu 拆卸或某处 Drop 卡住，看门狗在宽限期后强制退出。
        // #189：走到这里说明是正常退出，写 clean-exit stamp（下次启动据此区分异常退出）。
        crate::core::crash_reporter::mark_clean_exit();
        crate::platform::arm_quit_watchdog();
    }

    // #206 S1：eframe 0.34+ 把 App::update 拆成 logic（纯状态，无 UI）+ ui（绘制）。
    // S1 策略：原 update 全身放进 ui（等价旧行为）；logic 空实现。
    // S2（#207）补：把非绘制的状态/轮询驱动（无 UI 侧效应）拆进 logic；只把
    // 「绘制 + 输入驱动的 UI 动作 + 面板/弹窗」留在 ui，轮询调用点同步採到 logic，
    // 防一帧两跑。
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // 尽早登记，让 SSH 泵线程在终端 show() 之前就能 request_repaint。
        crate::ssh::set_repaint_context(ctx);
        // eframe 0.37 在错过 RedrawRequested（例如 Wayland 合成器迟迟不给
        // frame callback）时，上游只会跑 App::logic。原先只在 show() 或非活动
        // 窗格的 pump_ssh_only 里抽 SSH 队列，首屏提示符会停在通道里。
        // 在每次 logic 滴答抽走所有窗格的队列，再 request_full_paint：vendor
        // eframe 会为可见窗口武装 16ms WaitUntil，不依赖合成器再派发
        // RedrawRequested，也不依赖按键。不把唤醒完全交给 8s 重绘看门狗。
        let theme = self.theme_manager.current_theme().clone();
        let mut ssh_dirty = false;
        for tab in &mut self.tabs {
            for pane in &mut tab.panes {
                if pane.terminal.pump_ssh_messages(&theme) {
                    ssh_dirty = true;
                }
            }
        }
        let now = std::time::Instant::now();
        let awaiting_initial_prompt = self
            .tabs
            .iter()
            .any(|tab| {
                tab.panes
                    .iter()
                    .any(|pane| pane.terminal.wants_initial_prompt_repaint(now))
            });
        let (key_pressed, text_events, ime_commit) = ctx.input(|i| {
            crate::diag_walkthrough::key_event_counts(&i.events)
        });
        if crate::diag_walkthrough::should_log_logic()
            || key_pressed + text_events + ime_commit > 0
            || ssh_dirty
        {
            log::info!(
                target: crate::diag_walkthrough::TARGET,
                "App::logic tick={} ui_ticks={} show_ticks={} ctx_set={} awaiting_initial_prompt={} ssh_dirty={} request_repaint_16ms={} keys_pressed={} text_events={} ime_commit={}",
                crate::diag_walkthrough::logic_count(),
                crate::diag_walkthrough::ui_count(),
                crate::diag_walkthrough::show_count(),
                crate::ssh::has_repaint_context(),
                awaiting_initial_prompt,
                ssh_dirty,
                ssh_dirty || awaiting_initial_prompt,
                key_pressed,
                text_events,
                ime_commit,
            );
        }
        if ssh_dirty || awaiting_initial_prompt {
            request_full_paint(ctx, frame);
        }
        // 监控：`exec` 由 shell 泵串行执行，在此处轮询结果并驱动自动刷新。
        // 掳出 ui（#207）：无论面板是否可见、无论是否重绘，每帧恰好跑一次。
        self.monitor_panel.update(ctx, self.show_monitor_panel);
        self.dispatch_monitor_alert_notifications(ctx);
        self.poll_team_service(ctx);
        self.poll_port_forward_panel();
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        crate::ssh::set_repaint_context(ctx);
        let (key_pressed, text_events, ime_commit) = ctx.input(|i| {
            crate::diag_walkthrough::key_event_counts(&i.events)
        });
        if crate::diag_walkthrough::should_log_ui() || key_pressed + text_events + ime_commit > 0 {
            log::info!(
                target: crate::diag_walkthrough::TARGET,
                "App::ui tick={} logic_ticks={} show_ticks={} ctx_set={} keys_pressed={} text_events={} ime_commit={}",
                crate::diag_walkthrough::ui_count(),
                crate::diag_walkthrough::logic_count(),
                crate::diag_walkthrough::show_count(),
                crate::ssh::has_repaint_context(),
                key_pressed,
                text_events,
                ime_commit,
            );
        }
        // macOS Option-as-Alt（#207）：首帧拿到 winit 窗口后补设一次（once 标记防重复）。
        #[cfg(target_os = "macos")]
        self.apply_macos_option_as_alt_once(frame);
        if let Some(url) = self.pending_ssh_url.take() {
            self.open_ssh_url(ctx, url);
        }
        if let Some(name) = self.pending_auto_connect_session.take() {
            if let Some(session) = self
                .session_manager
                .list_sessions()
                .iter()
                .find(|s| s.name == name)
                .cloned()
            {
                log::info!("GUI automation auto-connect: {name}");
                self.push_tab_connecting(ctx, &session);
            } else {
                log::warn!("GUI automation auto-connect session not found: {name}");
            }
        }
        self.hang_reporter.update_snapshot(HangSnapshot {
            status_message: status_message_body(&self.status_message).to_string(),
            tabs_count: self.tabs.len(),
            active_tab: self.active_tab,
            panel_state: format!(
                "fragment={} monitor={} ai={} sftp={} pf={} search={} rail_hidden={}",
                self.fragment_state.show_fragment_panel,
                self.show_monitor_panel,
                self.show_ai_panel,
                self.show_sftp_panel,
                self.show_port_forward_panel,
                self.terminal_search.open,
                self.activity_rail_collapsed
            ),
            busy_hint: {
                let mut parts = Vec::new();
                if self.team_service.is_busy() {
                    parts.push("team.busy");
                }
                if self.ai_panel.is_busy() {
                    parts.push("ai.busy");
                }
                if self.sftp_panel.is_busy() {
                    parts.push("sftp.busy");
                }
                if self
                    .tabs
                    .iter()
                    .any(|t| t.panes.iter().any(|p| p.terminal.is_connecting()))
                {
                    parts.push("ssh.connecting");
                }
                if self.dialog_flags.new_session {
                    parts.push("dialog.new_session");
                }
                if self.dialog_flags.edit_session {
                    parts.push("dialog.edit_session");
                }
                if self.dialog_flags.preferences {
                    parts.push("dialog.preferences");
                }
                if self.delete_session_confirm.is_some() {
                    parts.push("modal.delete_session");
                }
                if self.cmd_audit_confirm.is_some() {
                    parts.push("modal.cmd_audit");
                }
                if self.ai_danger_confirm.is_some() {
                    parts.push("modal.ai_danger");
                }
                parts.join(",")
            },
        });
        self.hang_reporter.heartbeat();
        crate::i18n::set_language(ctx, self.app_settings.ui_language);
        crate::ui::icons::UiIcons::reload_if_ppp_changed(ctx);
        self.apply_current_theme(ctx);
        self.poll_deferred_terminal_font(ctx);
        self.apply_responsive_layout(ctx);
        // 须在 Central 画终端之前：把 IME 从终端框让给 AI/表单(全角标点依赖此路径)。
        self.release_terminal_keyboard_if_ui_typing(ctx);
        self.poll_market_catalog_refresh(ctx);
        self.poll_market_catalog_debounce();
        self.poll_inherit_cwd_deliveries(ctx);
        self.update_tick(ctx);
        self.update_handle_close(ctx);

        #[cfg(target_os = "macos")]
        self.poll_native_menu_bar(ctx, frame);

        if self.route_terminal_copy_shortcut(ctx) {
            if ctx.input_mut(|i| crate::ui::terminal_keys::consume_terminal_copy_shortcut(i)) {
                self.copy_active_terminal_selection_shortcut(ctx);
            }
        }
        if self.route_edit_shortcuts_to_terminal(ctx) {
            if ctx.input_mut(|i| crate::ui::terminal_keys::consume_terminal_paste_shortcut(i)) {
                self.menu_paste_to_terminal(ctx);
            }
        }

        // ⌘⇧J / Ctrl+⇧J：快速片段选择器(FUNCTIONAL_SPEC §7：⌘J 为连接搜索)
        if self.app_global_shortcuts_enabled()
            && ctx.input(|i| {
                self.app_shortcut_overrides_terminal(i)
                    && i.modifiers.shift
                    && i.key_pressed(egui::Key::J)
                    && (i.modifiers.command || i.modifiers.ctrl)
            })
        {
            self.fragment_state.quick_selector.open = true;
        }
        // Ctrl/⌘+F：手册写明「终端内查找」。终端聚焦时也要拦截，不能进 PTY 变成 ^F。
        // 其它 TextEdit（AI 草稿、表单）聚焦时让位。
        {
            let take_find = self.terminal_search.open
                || self.active_terminal_has_keyboard_focus()
                || !ctx.egui_wants_keyboard_input();
            if take_find
                && (ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F))
                    || ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)))
            {
                self.toggle_terminal_search();
            }
        }
        if self.terminal_search.open {
            let step = ctx.input(|i| {
                if i.key_pressed(egui::Key::F3) {
                    Some(if i.modifiers.shift { -1 } else { 1 })
                } else {
                    None
                }
            });
            if let Some(delta) = step {
                self.terminal_search_step(delta);
            }
        }

        let theme = self.theme_manager.current_theme().clone();

        // 监控/团队/端口转发轮询已採到 `logic`（#207）：每帧一次、无重复驱动。
        show_team_fragment_editor_modal(
            ctx,
            &theme,
            &mut self.team_service,
            &mut self.fragment_state.team_fragment_editor,
            &mut self.fragment_state.team_fragment_conflict,
            &mut self.fragment_state.fragment_shortcut_store,
            &self.audit_logger,
        );
        show_team_fragment_conflict_modal(
            ctx,
            &theme,
            &mut self.team_service,
            &mut self.fragment_state.team_fragment_conflict,
            &self.audit_logger,
        );
        show_fragment_versions_modal(
            ctx,
            &theme,
            &mut self.team_service,
            &mut self.fragment_state.team_fragment_versions,
            &self.audit_logger,
        );
        show_fragment_shares_modal(
            ctx,
            &theme,
            &mut self.team_service,
            &mut self.fragment_state.team_fragment_shares,
            &self.audit_logger,
        );
        show_team_settings_modal(
            ctx,
            &theme,
            &mut self.team_service,
            &mut self.team_settings_dialog,
        );
        let mut analytics_action =
            crate::ui::fragment_analytics_dialog::FragmentAnalyticsUiAction::None;
        crate::ui::fragment_analytics_dialog::show_fragment_analytics_modal(
            ctx,
            &theme,
            &mut self.fragment_state.show_fragment_analytics_dialog,
            &mut self.fragment_state.fragment_analytics_range,
            &self.fragment_state.fragment_analytics_snapshot,
            &self.fragment_state.fragment_recommendations,
            &mut analytics_action,
        );
        match analytics_action {
            crate::ui::fragment_analytics_dialog::FragmentAnalyticsUiAction::Refresh => {
                self.refresh_fragment_analytics_dashboard();
            }
            crate::ui::fragment_analytics_dialog::FragmentAnalyticsUiAction::ExportJson => {
                self.export_fragment_analytics_json(ctx);
            }
            crate::ui::fragment_analytics_dialog::FragmentAnalyticsUiAction::ExportEfficiencyReport => {
                self.export_efficiency_report(ctx);
            }
            crate::ui::fragment_analytics_dialog::FragmentAnalyticsUiAction::ExportEfficiencyReportPdf => {
                self.export_efficiency_report_pdf(ctx);
            }
            crate::ui::fragment_analytics_dialog::FragmentAnalyticsUiAction::AddRecommendation(i) => {
                self.add_fragment_from_recommendation(ctx, i);
            }
            crate::ui::fragment_analytics_dialog::FragmentAnalyticsUiAction::None => {}
        }
        let batch_targets =
            self.build_batch_targets(ctx, self.batch_exec_dialog.include_team_servers);
        let batch_action = self.batch_exec_dialog.show_modal(
            ctx,
            &theme,
            &batch_targets,
            self.batch_exec_rx.as_ref(),
        );
        match batch_action {
            BatchExecUiAction::Run => self.start_batch_exec(ctx),
            BatchExecUiAction::CopyResults => {
                let text = crate::core::batch_exec::format_batch_results_for_clipboard(
                    &self.batch_exec_dialog.results,
                );
                ctx.copy_text(text);
            }
            BatchExecUiAction::None => {}
        }
        let replaying_id = self
            .send_replay
            .as_ref()
            .map(|replay| replay.sequence_id.clone());
        let session_connected = self.active_connected_pane().is_some();
        let seq_action = self.fragment_state.send_sequence_dialog.show(
            ctx,
            &theme,
            &mut self.fragment_state.send_sequences,
            session_connected,
            replaying_id.as_deref(),
        );
        match seq_action {
            crate::ui::send_sequence_dialog::SendSequenceUiAction::None => {}
            crate::ui::send_sequence_dialog::SendSequenceUiAction::Replay(id) => {
                self.start_send_sequence(ctx, &id);
            }
            crate::ui::send_sequence_dialog::SendSequenceUiAction::Stop => {
                self.stop_send_sequence(ctx, true);
            }
        }
        let replay_deleted = self
            .send_replay
            .as_ref()
            .map(|replay| replay.sequence_id.clone())
            .is_some_and(|id| self.fragment_state.send_sequences.get(&id).is_none());
        if replay_deleted {
            self.stop_send_sequence(ctx, false);
        }
        let go_to_login = self
            .team_members_dialog
            .show_modal(ctx, &theme, &mut self.team_service);
        if go_to_login {
            self.open_preferences_team_sync(ctx);
        }
        self.try_flush_pending_fragment_insert(ctx);
        if self.command_history.poll_background_load() {
            ctx.request_repaint();
        }
        if self.fragment_state.paste_history.poll_background_load() {
            ctx.request_repaint();
        }
        self.fragment_state.paste_history.poll_save();
        self.poll_command_history_from_active_tab();
        self.flush_deferred_candidate_toast(ctx);
        self.poll_connect_audit_from_tabs(ctx);
        self.poll_session_log_commands();
        self.append_terminal_output_logs();

        if let Some(ti) = self.active_tab {
            if let Some(pane) = self.tabs.get_mut(ti).and_then(|t| t.active_pane_mut()) {
                for p in pane.terminal.take_drop_upload_paths() {
                    self.enqueue_upload_for_active_tab(ctx, p);
                }
            }
        }
        for p in ctx.input(crate::ui::terminal::TerminalView::unplaced_dropped_files) {
            log::info!("file dropped without pointer position, routing to active tab: {}", p.display());
            self.enqueue_upload_for_active_tab(ctx, p);
        }

        let now = Instant::now();
        use crate::core::{
            schedule_after_unexpected_disconnect, TabReconnectSchedule,
            DEFAULT_MAX_RECONNECT_ATTEMPTS,
        };
        // 已经连上的标签不再占用自动重连预算，下一轮意外断开从 0 开始计。
        for tab in &mut self.tabs {
            for pane in &mut tab.panes {
                if pane.terminal.is_connected()
                    && (pane.ssh_auto_reconnect_attempts != 0
                        || pane.ssh_auto_reconnect_next.is_some())
                {
                    pane.ssh_auto_reconnect_next = None;
                    pane.ssh_auto_reconnect_attempts = 0;
                }
            }
        }
        let schedules: Vec<TabReconnectSchedule> = self
            .tabs
            .iter()
            .map(|t| {
                let p = t.active_pane();
                TabReconnectSchedule {
                    next_fire: p.and_then(|p| p.ssh_auto_reconnect_next),
                    attempts: p.map(|p| p.ssh_auto_reconnect_attempts).unwrap_or(0),
                }
            })
            .collect();
        let due: Vec<usize> = schedules
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                if !self.tab_auto_reconnect_enabled(&self.tabs[i].primary_session_id()) {
                    return None;
                }
                s.next_fire.filter(|t| now >= *t).map(|_| i)
            })
            .collect();
        for i in due {
            self.reconnect_tab_at_inner(ctx, i, false);
        }
        for i in 0..self.tabs.len() {
            let sid = self.tabs[i].primary_session_id();
            if !self.tab_auto_reconnect_enabled(&sid) {
                if let Some(pane) = self.tabs.get_mut(i).and_then(|t| t.active_pane_mut()) {
                    let _ = pane.terminal.take_unexpected_disconnect_notified();
                }
                continue;
            }
            let notified = self
                .tabs
                .get_mut(i)
                .and_then(|t| t.active_pane_mut())
                .map(|p| p.terminal.take_unexpected_disconnect_notified());
            if notified == Some(true) {
                let pane = self.tabs[i].active_pane();
                let sched = TabReconnectSchedule {
                    next_fire: pane.and_then(|p| p.ssh_auto_reconnect_next),
                    attempts: pane.map(|p| p.ssh_auto_reconnect_attempts).unwrap_or(0),
                };
                let (new_sched, status) = schedule_after_unexpected_disconnect(
                    sched,
                    DEFAULT_MAX_RECONNECT_ATTEMPTS,
                    now,
                );
                if let Some(pane) = self.tabs.get_mut(i).and_then(|t| t.active_pane_mut()) {
                    pane.ssh_auto_reconnect_next = new_sched.next_fire;
                    pane.ssh_auto_reconnect_attempts = new_sched.attempts;
                }
                if let Some(s) = status {
                    match s {
                        crate::core::ReconnectStatus::GaveUp { .. } => {
                            self.notify_ssh_reconnect_error(
                                ctx,
                                i,
                                Self::format_reconnect_status(ctx, s),
                            );
                        }
                        crate::core::ReconnectStatus::Scheduled { .. } => {
                            self.notify_auto(Self::format_reconnect_status(ctx, s));
                        }
                    }
                }
            }
        }

        // FUNCTIONAL_SPEC §2.4：非当前标签/窗格仍消费 SSH 输出。
        let active_tab = self.active_tab;
        let mut inactive_tab_vte_dirty = false;
        let mut pending_trigger_toasts: Vec<(
            String,
            crate::capability::Severity,
            String,
            String,
        )> = Vec::new();
        for (ti, tab) in self.tabs.iter_mut().enumerate() {
            let tab_focused = active_tab == Some(ti);
            for (pi, pane) in tab.panes.iter_mut().enumerate() {
                let focused = tab_focused && tab.active_pane == pi;
                if !focused && pane.terminal.pump_ssh_only(&theme) {
                    inactive_tab_vte_dirty = true;
                }
            }
            // #93：任一 pane 的 BEL / SessionEnded → 未聚焦 tab 置 needs_attention。
            // 活动标签响铃/结束不持久角标（用户已在看）。
            // #119：后台标签的 Notify → 注意点；Toast 在循环外发，避免借 self。
            // 活动标签吞掉 Notify，避免切走后再冒出来。不碰 DecorateLink，也不清历史角标。
            if !tab_focused {
                let mut attention = false;
                for pane in tab.panes.iter_mut() {
                    if pane.terminal.take_pending_bell()
                        || pane.terminal.take_pending_attention_ended()
                    {
                        attention = true;
                    }
                    // #390：Agent 状态红绿灯。blocked（等审批/输入）→ 未聚焦标签置
                    // needs_attention；clear → 清记录。聚焦标签只更新记录不标角标。
                    if let Some(status) = pane.terminal.take_program_status() {
                        let blocked =
                            status.state == crate::terminal::program_status::ProgramState::Blocked;
                        // clear = 程序主动撤记录；清掉本地缓存与注意力角标。
                        pane.agent_status = if status.state
                            == crate::terminal::program_status::ProgramState::Clear
                        {
                            None
                        } else {
                            Some(status)
                        };
                        if blocked {
                            attention = true;
                        }
                    }
                    let title = pane.title.clone();
                    for act in pane.terminal.take_pending_notifies() {
                        let crate::capability::ModuleAction::Notify {
                            severity,
                            text,
                            attention: mark_attention,
                            dedupe_key,
                        } = act
                        else {
                            continue;
                        };
                        if mark_attention {
                            attention = true;
                        }
                        pending_trigger_toasts.push((title.clone(), severity, text, dedupe_key));
                    }
                }
                if attention {
                    tab.needs_attention = true;
                }
            } else {
                for pane in tab.panes.iter_mut() {
                    let _ = pane.terminal.take_pending_bell();
                    let _ = pane.terminal.take_pending_attention_ended();
                    let _ = pane.terminal.take_pending_notifies();
                    // #390：聚焦标签也取走载荷（避免滞留），但只更新记录、不置角标。
                    if let Some(status) = pane.terminal.take_program_status() {
                        pane.agent_status = if status.state
                            == crate::terminal::program_status::ProgramState::Clear
                        {
                            None
                        } else {
                            Some(status)
                        };
                    }
                }
            }
            // #392：每帧取走语义 OSC 载荷（进度 / 目录 / 标题），聚焦与否都更新——
            // 它们是持续状态而非一次性事件，不存在「切走再冒出来」的打扰问题。
            for (pane_idx, pane) in tab.panes.iter_mut().enumerate() {
                // #419 点查跟进（A 方案）：terminal 侧目录因手敲 cd / 带外刷新更新后，
                // 同步回 pane 缓存，保证所有继承入口（新标签 / 分屏 / 复制标签）
                // 拿到同一份最新目录，而不是只认 OSC 7 的 pane 旧值。
                if let Some(cwd) = pane.terminal.shell_cwd() {
                    if pane.shell_cwd.as_deref() != Some(cwd) {
                        pane.shell_cwd = Some(cwd.to_string());
                    }
                }
                if let Some(p) = pane.terminal.take_progress() {
                    pane.progress = if p.state == crate::terminal::sem_osc::ProgressState::Remove {
                        None
                    } else {
                        Some(p)
                    };
                }
                if let Some(c) = pane.terminal.take_cwd() {
                    let changed = pane.shell_cwd.as_deref() != Some(c.path.as_str());
                    pane.shell_cwd = Some(c.path.clone());
                    // 复审软注：terminal 侧 shell_cwd 同步，新标签继承两通道取一。
                    pane.terminal.sync_shell_cwd(&c.path);
                    // #392：SFTP 面板已开时跟随 shell 目录变化（自动 cd 场景同样生效）；
                    // 面板没开不主动弹，避免打扰。
                    if changed
                        && self.show_sftp_panel
                        && tab_focused
                        && tab.active_pane == pane_idx
                    {
                        self.sftp_panel
                            .jump_to_remote_dir(std::path::PathBuf::from(&c.path));
                    }
                }
                if let Some(t) = pane.terminal.take_title() {
                    // 手动命名优先：title_pinned 时只存不显示。
                    pane.dynamic_title = Some(t);
                }
            }
        }
        for (label, severity, text, dedupe_key) in pending_trigger_toasts {
            self.fire_output_trigger_toast(ctx, &label, severity, &text, &dedupe_key);
        }
        if inactive_tab_vte_dirty {
            ctx.request_repaint_after(Duration::from_millis(120));
        }

        // SCP 直传结果(`TerminalView::start_upload` 后台线程)
        let mut upload_toast: Option<(bool, String)> = None;
        for tab in &mut self.tabs {
            for pane in tab.panes.iter_mut() {
                if let Some(res) = pane.terminal.poll_upload_result() {
                    upload_toast = Some(match res {
                        Ok(path) => (
                            true,
                            format!(
                                "{}{}",
                                crate::i18n::tr(ctx, "File upload finished: ", "文件上传完成："),
                                path
                            ),
                        ),
                        Err(e) => (
                            false,
                            format!(
                                "{} {}",
                                crate::i18n::tr(ctx, "File upload failed: ", "文件上传失败："),
                                e
                            ),
                        ),
                    });
                    break;
                }
            }
            if upload_toast.is_some() {
                break;
            }
        }
        if let Some((ok, msg)) = upload_toast {
            if ok {
                self.notify_success(msg);
            } else {
                self.notify_error(msg);
            }
        }

        // 检查是否有终端等待 rz 上传文件(ZMODEM：`start_rz_upload`，非 SCP `start_upload`)
        if let Some(terminal) = self.current_terminal() {
            if terminal.pending_rz_upload {
                let picked = if crate::ui::sftp_panel::SftpPanel::gui_automation_enabled() {
                    crate::ui::sftp_panel::SftpPanel::gui_automation_zmodem_local_path()
                } else {
                    FileDialog::new()
                        .set_title(crate::i18n::tr(
                            ctx,
                            "Choose file for remote upload (rz)",
                            "选择要上传到远端(rz)的文件",
                        ))
                        .pick_file()
                };
                if let Some(path) = picked {
                    if let Some(t) = self.current_terminal_mut() {
                        t.pending_rz_upload = false;
                    }
                    self.notify_auto(format!(
                        "{} {}",
                        crate::i18n::tr(ctx, "ZMODEM upload:", "ZMODEM 上传："),
                        path.display()
                    ));
                    if let Some(t) = self.current_terminal_mut() {
                        match t.start_rz_upload(path.as_path()) {
                            Ok(()) => {
                                self.notify_auto(format!(
                                    "{} {}",
                                    crate::i18n::tr(ctx, "ZMODEM started:", "ZMODEM 已启动:"),
                                    path.display()
                                ));
                            }
                            Err(e) => {
                                t.end_rz_handshake_capture();
                                self.notify_error(format!(
                                    "{} {}",
                                    crate::i18n::tr(
                                        ctx,
                                        "ZMODEM launch failed:",
                                        "ZMODEM 启动失败："
                                    ),
                                    e
                                ));
                            }
                        }
                    }
                } else {
                    self.notify_auto(
                        if crate::ui::sftp_panel::SftpPanel::gui_automation_enabled() {
                            crate::i18n::tr(
                                ctx,
                                "GUI automation: ZMODEM local file not found",
                                "GUI 自动化：未找到 ZMODEM 本机文件",
                            )
                            .to_string()
                        } else {
                            crate::i18n::tr(ctx, "rz upload cancelled", "rz 上传已取消").to_string()
                        },
                    );
                    if let Some(t) = self.current_terminal_mut() {
                        t.end_rz_handshake_capture();
                        t.clear_rz_control_mode();
                    }
                }
            }
        }

        // GUI E2E(MISTTERM_GUI_AUTOMATION=1)：专用快捷键，均在 global_shortcuts_blocked 之外处理。
        // Ctrl+Shift+Backspace 关闭新建会话弹窗(勿用 Esc 组合：Windows Ctrl+Shift+Esc 打开任务管理器)
        // Ctrl+Shift+S 切换 SFTP；Ctrl+Shift+F7 打开命令片段库；Ctrl+Shift+F9/F10 上传/下载 MISTTERM_E2E_FILE
        if crate::ui::sftp_panel::SftpPanel::gui_automation_enabled() {
            if self.dialog_flags.new_session
                && ctx.input_mut(|i| {
                    i.consume_key(
                        egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                        egui::Key::Backspace,
                    )
                })
            {
                self.dialog_flags.new_session = false;
                self.reset_new_session_form();
            }
            if ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::S)
            }) {
                self.toggle_sftp_panel(ctx);
            }
            // Ctrl+Shift+Y：强制打开命令片段侧栏（勿用 Ctrl+Shift+U：上下分屏；勿带 Alt：易被系统吞）
            if ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Y)
            }) {
                if self.ensure_right_dock_allowed_or_warn(ctx) {
                    self.open_right_dock_panel(ActiveRightDock::Fragment);
                }
            }
            if ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::F7)
            }) {
                self.fragment_state.fragment_library.open_new_for_gui_automation();
            }
            if ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::F8)
            }) {
                self.fragment_state.fragment_library.begin_shortcut_capture_for_gui_automation();
            }
            if ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::F6)
            }) {
                self.fragment_state.fragment_library.request_save_for_gui_automation();
            }
            if ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::F5)
            }) {
                self.fragment_state.fragment_library.close_for_gui_automation();
            }
            let sftp_handle = self
                .active_tab
                .and_then(|idx| self.tabs.get(idx))
                .and_then(|t| t.active_terminal())
                .and_then(|term| term.sftp_session_for_ops());
            if let Some(handle) = sftp_handle {
                let upload = ctx.input_mut(|i| {
                    i.consume_key(
                        egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                        egui::Key::F9,
                    )
                });
                let download = ctx.input_mut(|i| {
                    i.consume_key(
                        egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                        egui::Key::F10,
                    )
                });
                if upload {
                    self.sftp_panel.run_gui_automation_upload(ctx, &handle);
                }
                if download {
                    self.sftp_panel.run_gui_automation_download(ctx, &handle);
                }
                self.sftp_panel
                    .tick_sftp_jobs(&handle, ctx, &self.audit_logger);
            }
        }

        if self.app_global_shortcuts_enabled() {
            // Ctrl/⌘+N：新建连接（手册 / ARCHITECTURE）。终端聚焦时也要拦截，不能进 PTY 变成 ^N。
            // 其它 TextEdit 聚焦时让位；弹窗已开时 global_shortcuts_blocked 会挡住整段。
            let take_new = self.active_terminal_has_keyboard_focus()
                || !ctx.egui_wants_keyboard_input();
            if take_new
                && (ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::N))
                    || ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::N)))
            {
                self.dialog_flags.new_session = true;
            }
            if ctx.input(|i| {
                self.app_tab_navigation_enabled()
                    && crate::ui::keyboard_shortcuts::new_tab_shortcut_pressed(i)
            }) {
                self.open_new_tab_from_selection(ctx);
            }
            // Ctrl+Alt+T / ⌘⌥T：终端聚焦时也要拦。原来走 app_shortcut_overrides_terminal()，
            // 它在终端聚焦时恒为 false，于是这组键落进 PTY 变成 `^T` 加一串字符——而侧栏和
            // 发版说明都写着这组键能开本机终端。判据与 Ctrl+N 同口径：终端有焦点就归 App，
            // 否则只在没有 egui 输入框吃键时才拦（弹窗由 global_shortcuts_blocked 挡）。
            // 不能改成「!egui_wants_keyboard_input」单判：终端聚焦时 egui focus 落在终端的
            // IME 控件上，这个值是 true，快捷键会整组失效（实测过）。
            let take_local_shell_shortcut =
                crate::ui::keyboard_shortcuts::local_shell_shortcut_armed(
                    self.global_shortcuts_blocked(),
                    self.active_terminal_has_keyboard_focus(),
                    ctx.egui_wants_keyboard_input(),
                );
            if ctx.input_mut(|i| {
                take_local_shell_shortcut
                    && crate::ui::keyboard_shortcuts::consume_local_shell_shortcut(i)
            }) {
                self.open_local_shell_tab(ctx);
            }
            if ctx.input_mut(|i| {
                crate::ui::terminal_keys::app_jk_search_armed(
                    self.active_terminal_has_keyboard_focus(),
                ) && crate::ui::keyboard_shortcuts::consume_primary_key(i, egui::Key::J)
            }) {
                self.focus_sidebar_connection_search(ctx);
            }
            if ctx.input_mut(|i| {
                crate::ui::terminal_keys::app_jk_search_armed(
                    self.active_terminal_has_keyboard_focus(),
                ) && crate::ui::keyboard_shortcuts::consume_primary_key(i, egui::Key::K)
            }) {
                // 失焦主键：macOS ⌘K，Win/Linux Ctrl+K。聚焦时上面的 armed 为假，Ctrl+K 进 PTY。
                self.open_command_palette(ctx);
            }
            // ⌘B / Ctrl+B：沉浸式模式（藏活动栏+菜单，标签进顶栏）
            if ctx.input(|i| {
                self.app_shortcut_overrides_terminal(i)
                    && Self::input_primary_mod(i)
                    && !i.modifiers.shift
                    && !i.modifiers.alt
                    && i.key_pressed(egui::Key::B)
            }) {
                self.toggle_activity_rail();
            }
            // Ctrl/⌘+Shift+A = Select All (menu accel). AI uses Ctrl/⌘+Shift+I.
            if ctx.input_mut(|i| {
                crate::ui::keyboard_shortcuts::consume_primary_shift_key(i, egui::Key::A)
            }) {
                self.menu_select_all_for_context(ctx);
            }
            // ⌘⇧P / Ctrl+Shift+P：粘贴历史。一次粘贴仍是 ⌘V / Ctrl+Shift+V。
            if ctx.input_mut(|i| {
                crate::ui::keyboard_shortcuts::consume_primary_shift_key(i, egui::Key::P)
            }) {
                self.menu_open_paste_history(ctx);
            }
            if ctx.input_mut(|i| {
                crate::ui::keyboard_shortcuts::consume_primary_shift_key(i, egui::Key::I)
            }) {
                self.toggle_ai_panel(ctx);
            }
            if ctx.input_mut(|i| {
                crate::ui::keyboard_shortcuts::consume_primary_shift_key(i, egui::Key::L)
            }) {
                self.send_terminal_selection_to_ai(ctx);
            }
            if ctx.input(|i| {
                self.app_tab_navigation_enabled()
                    && crate::ui::keyboard_shortcuts::close_tab_shortcut_pressed(i)
            }) {
                self.request_close_active_tab();
            }
            if ctx.input(|i| {
                self.app_tab_navigation_enabled()
                    && crate::ui::keyboard_shortcuts::split_pane_focus_shortcut_pressed(i)
            }) {
                if let Some(idx) = self.active_tab {
                    if self.tabs.get(idx).is_some_and(|t| t.is_split()) {
                        self.tabs[idx].cycle_active_pane();
                        ctx.request_repaint();
                    }
                }
            }
            // 分屏：⌘⇧D / Ctrl+Shift+D 左右，⌘⇧U / Ctrl+Shift+U 上下
            if ctx.input_mut(|i| {
                crate::ui::keyboard_shortcuts::consume_primary_shift_key(i, egui::Key::D)
            }) {
                if let Some(idx) = self.active_tab {
                    self.split_tab_at(ctx, idx, crate::ui::tab_pane::TabLayout::SplitHorizontal);
                }
            }
            if ctx.input_mut(|i| {
                crate::ui::keyboard_shortcuts::consume_primary_shift_key(i, egui::Key::U)
            }) {
                if let Some(idx) = self.active_tab {
                    self.split_tab_at(ctx, idx, crate::ui::tab_pane::TabLayout::SplitVertical);
                }
            }
            if ctx.input_mut(|i| {
                crate::ui::keyboard_shortcuts::consume_primary_shift_key(i, egui::Key::B)
            }) {
                self.toggle_broadcast_input(ctx);
            }
            if ctx.input(|i| {
                self.app_shortcut_overrides_terminal(i)
                    && Self::input_primary_mod(i)
                    && i.key_pressed(egui::Key::E)
            }) {
                if let Some(ref sid) = self.selected_session_id.clone() {
                    self.open_edit_session_dialog(sid);
                } else {
                    let accel = crate::platform::accel("E");
                    self.notify_auto(match crate::i18n::language(ctx) {
                        crate::i18n::UiLanguage::En => format!(
                            "Select a connection on the left first ({accel} edits the profile)."
                        ),
                        crate::i18n::UiLanguage::Zh => {
                            format!("请先在左侧选择一个连接（{} 编辑会话配置）", accel,)
                        }
                    });
                }
            }
            if ctx.input(|i| {
                self.app_shortcut_overrides_terminal(i)
                    && i.key_pressed(egui::Key::R)
                    && i.modifiers.ctrl
                    && !i.modifiers.command
            }) {
                if self
                    .current_terminal()
                    .map(|t| t.is_connected())
                    .unwrap_or(false)
                {
                    if self.command_history_overlay.open {
                        let n = self
                            .command_history
                            .search(&self.command_history_overlay.query, true)
                            .len();
                        self.command_history_overlay.cycle_match(n);
                    } else {
                        self.close_competing_business_dialogs_for(BusinessDialog::CommandHistory);
                        self.command_history_overlay.open_new();
                    }
                } else {
                    let a = crate::platform::terminal_history_accel();
                    self.notify_auto(match crate::i18n::language(ctx) {
                        crate::i18n::UiLanguage::En => {
                            format!("Connect first, then use {a} to search command history",)
                        }
                        crate::i18n::UiLanguage::Zh => {
                            format!("请先连接终端后再使用 {} 搜索命令历史", a)
                        }
                    });
                }
            }
            let overrides_terminal = ctx.input(|i| self.app_shortcut_overrides_terminal(i));
            if crate::ui::keyboard_shortcuts::consume_preferences_shortcut(ctx, overrides_terminal) {
                self.open_preferences_dialog();
            }
            let primary_tab_cycle = ctx.input(|i| {
                if self.app_tab_navigation_enabled()
                    && Self::input_primary_mod(i)
                    && i.key_pressed(egui::Key::Tab)
                {
                    Some(i.modifiers.shift)
                } else {
                    None
                }
            });
            match primary_tab_cycle {
                Some(true) => self.switch_to_prev_tab(),
                Some(false) => self.switch_to_next_tab(),
                None => {}
            }
            if self.app_tab_navigation_enabled() {
                for n in 1u8..=9u8 {
                    let Some(key) = crate::ui::keyboard_shortcuts::tab_index_key(n) else {
                        continue;
                    };
                    if ctx.input(|i| {
                        crate::ui::keyboard_shortcuts::tab_switch_modifiers(i) && i.key_pressed(key)
                    }) {
                        let idx = (n - 1) as usize;
                        if idx < self.tabs.len() {
                            self.switch_tab_to_index(idx);
                        }
                        break;
                    }
                }
            }
        }

        let terminal_wants_delete_for_pty = self
            .active_tab
            .and_then(|i| self.tabs.get(i))
            .and_then(|t| t.active_terminal().map(|term| term.is_terminal_focused()))
            .unwrap_or(false);

        if !self.global_shortcuts_blocked()
            && !terminal_wants_delete_for_pty
            && self.delete_session_confirm.is_none()
            && ctx.input(|i| {
                i.key_pressed(egui::Key::Delete)
                    && !i.modifiers.command
                    && !i.modifiers.ctrl
                    && !i.modifiers.alt
            })
        {
            if let Some(ref sid) = self.selected_session_id.clone() {
                if let Some(s) = self.session_manager.get_session(sid) {
                    self.delete_session_confirm = Some((sid.clone(), s.name.clone()));
                }
            }
        }

        // 片段自定义快捷键：终端聚焦时也要生效，并吞掉按键避免进 PTY。
        if self.app_global_shortcuts_enabled()
            && !self.fragment_state.fragment_library.open
            && !self.fragment_state.send_sequence_dialog.open
            && !self.rule_manager_dialog.open
            && !self.fragment_state.team_fragment_editor.open
            && !self.fragment_state.team_fragment_editor.capturing_shortcut
        {
            if let Some(fid) = self.poll_fragment_shortcut(ctx) {
                if let Some(frag) = self.resolve_fragment_stats_by_id(&fid) {
                    self.begin_fragment_insert(ctx, &frag, false);
                } else if self.fragment_state.fragment_shortcut_store.clear(&fid) {
                    // 片段已被删掉（比如团队同步删了），顺手把快捷键也去掉。
                    let _ = self.fragment_state.fragment_shortcut_store.save();
                }
            }
        }

        self.render_workspace_shell(ctx, ui, frame, &theme);
        let output_trigger_enabled = self
            .module_registry
            .is_enabled(crate::modules::output_trigger::MODULE_ID);
        self.rule_manager_dialog.show(
            ctx,
            &theme,
            &self.output_trigger_rules,
            &self.display_link_rules,
            &self.cmd_audit_personal_rules,
            &self.cmd_audit_engine,
            output_trigger_enabled,
            self.module_registry
                .is_enabled(crate::modules::display_link::MODULE_ID),
            self.module_registry
                .is_enabled(crate::modules::cmd_audit_local::MODULE_ID),
            Some(&self.module_registry),
            &mut self.app_settings,
        );
        self.poll_paste_history_notes();
        // #201：前台/标签激活自动重连（含标签切换待检项）。
        self.poll_foreground_reconnect(ctx);
        self.process_typed_enter_audit(ctx);
        self.pump_send_sequence(ctx);
        // 须在终端/非活动窗格泵完 SSH 之后再取 MIST_AUDIT，否则本帧事件会空转。
        self.poll_server_audit_from_tabs(ctx);
        self.drain_interactive_exec_records();
        self.process_ai_bridge(ctx);
        // 复盘草稿（#67）：泵生成结果 → 消费保存请求；预览在右 dock Foreground。
        self.poll_postmortem_generation(ctx);
        self.poll_postmortem_save();
        self.postmortem_dialog.team_logged_in = self.team_service.is_logged_in();
        // 须在 bridge / agent 把意图写入总线之后再 drain，保证同帧生效。
        self.process_actions(ctx);
        // 须在所有 UI(含终端 IME 框)画完之后。
        self.finish_terminal_copy_shortcut(ctx);

        // 事件优先：获焦 / 解除遮挡立刻重绘；平台不报这些事件时才靠长间隔兜底。
        self.poll_viewport_visibility_repaint(ctx);
        ctx.request_repaint_after(IDLE_SELF_HEAL_REPAINT);
    }
}

impl MistTermApp {
    /// 执行命令片段(⌘J 快速选择)：会话占位符展开；片段库变量与 `<自定义>` 占位符弹窗填写。
    fn execute_fragment(&mut self, ctx: &egui::Context, fragment: &FragmentStats) {
        self.fragment_state.fragment_insert_only = false;
        if self.selected_session_id.is_none() {
            self.notify_auto(
                crate::i18n::tr(
                    ctx,
                    "Select a session on the left first",
                    "请先选择左侧会话",
                )
                .to_string(),
            );
            return;
        }
        self.audit_logger.record(
            AuditEvent::new(
                AuditCategory::Fragment,
                "fragment.execute",
                AuditOutcome::Success,
            )
            .with_resource(&fragment.id)
            .with_detail(serde_json::json!({ "title": fragment.title })),
        );

        if fragment.has_variables() {
            self.fragment_state.variable_dialog.open = true;
            self.fragment_state.variable_dialog.fragment_id = Some(fragment.id.clone());
            self.fragment_state.variable_dialog.fragment_title =
                crate::i18n::fragment_display_title(ctx, fragment);
            self.fragment_state.variable_dialog.values = fragment.variable_defaults();
            self.fragment_state.variable_dialog.command_edit =
                self.build_fragment_command_preview(fragment, &self.fragment_state.variable_dialog.values);
            self.fragment_state.variable_dialog.paste_after_fill = false;
            self.fragment_state.variable_dialog.focus_first_input = true;
            self.fragment_state.variable_dialog.last_finalize_error = None;
            return;
        }

        let session = self
            .selected_session_id
            .as_deref()
            .and_then(|sid| self.session_manager.get_session(sid));
        let rhai_ctx = merge_rhai_context(session, &HashMap::new());
        let after_rhai = match expand_rhai_blocks(&fragment.command, &rhai_ctx) {
            Ok(s) => s,
            Err(e) => {
                self.notify_error(crate::i18n::localize_fragment_expr_error(
                    crate::i18n::language(ctx),
                    &e,
                ));
                return;
            }
        };
        let expanded =
            expand_command_template(&after_rhai, session, &std::collections::HashMap::new());
        let needs = placeholders_needing_user(&expanded);

        if needs.is_empty() {
            let start = std::time::Instant::now();
            if let Some(session_id) = &self.selected_session_id {
                let idx = self
                    .active_tab
                    .filter(|&i| {
                        i < self.tabs.len() && self.tabs[i].primary_session_id() == *session_id
                    })
                    .or_else(|| {
                        self.tabs
                            .iter()
                            .position(|t| t.primary_session_id() == *session_id)
                    });
                if let Some(idx) = idx {
                    if self.tabs[idx]
                        .active_terminal()
                        .map(|t| t.is_connected())
                        .unwrap_or(false)
                    {
                        if self.send_audited_command_at(ctx, idx, &expanded)
                            != CommandSendResult::Sent
                        {
                            return;
                        }
                        let dur_ms = start.elapsed().as_millis().max(1) as u64;
                        self.record_fragment_execution(fragment.id.as_str(), true, dur_ms);
                        self.notify_auto(format!(
                            "{} {}",
                            crate::i18n::tr(ctx, "Executed snippet:", "已执行片段："),
                            fragment.title
                        ));
                    } else {
                        self.insert_fragment_at_tab_index(
                            ctx,
                            idx,
                            Some(fragment.id.as_str()),
                            &expanded,
                        );
                    }
                } else {
                    self.notify_auto(
                        crate::i18n::tr(
                            ctx,
                            "Open a terminal tab for this session",
                            "请为当前会话打开终端标签",
                        )
                        .to_string(),
                    );
                }
            }
            self.fragment_state.quick_selector.open = false;
            return;
        }

        self.fragment_state.pending_fragment_id = Some(fragment.id.clone());
        self.fragment_state.pending_fragment_name = crate::i18n::fragment_display_title(ctx, fragment);
        self.fragment_state.pending_fragment_command = expanded;
        self.fragment_state.pending_fragment_vars = needs.into_iter().map(|k| (k, String::new())).collect();
        self.sync_pending_fragment_command_edit();
        self.fragment_state.fragment_vars_completion = FragmentVarsCompletion::QuickExecuteSend;
        // #493：弹窗刚打开即聚焦第一个变量输入框（与 #488 / #491 一致）。
        self.fragment_state.pending_fragment_vars_focus_first = true;
        self.fragment_state.show_fragment_vars_dialog = true;
    }

    /// 空标签时的起点：两个能点的动作，不再用会被裁掉的居中说明。
    fn show_welcome(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let theme = self.theme_manager.current_theme().clone();
        let s = ui.available_size();
        let has_saved_hosts = !self.session_manager.list_sessions().is_empty();
        // 有「打开已有连接」时略加宽，三钮仍落在居中卡片内（#363 紧凑布局，勿再对半切）。
        let card_w = (if has_saved_hosts { 520.0_f32 } else { 420.0 }).min((s.x - 32.0).max(220.0));
        let card_h = 230.0_f32.min(s.y.max(1.0));
        let origin = egui::pos2(
            ui.cursor().min.x + ((s.x - card_w).max(0.0) * 0.5),
            ui.cursor().min.y + ((s.y - card_h).max(0.0) * 0.32),
        );
        let rect = egui::Rect::from_min_size(origin, egui::vec2(card_w, card_h));
        ui.allocate_rect(rect, egui::Sense::hover());
        let mut card = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Center)),
        );
        let title_font = crate::platform::ui_font_id(theme.font_size_panel_title() + 6.0);
        let body_font = crate::platform::ui_font_id(theme.font_size_body());
        let caption_font = crate::platform::ui_font_id(theme.font_size_caption());
        card.add_space(8.0);
        card.label(
            egui::RichText::new("MistTerm")
                .font(title_font)
                .strong()
                .color(theme.text_primary()),
        );
        card.add_space(8.0);
        card.label(
            egui::RichText::new(crate::i18n::tr(
                &ctx,
                "Open a local terminal, or add a server.",
                "先开本机终端，或添加一台服务器。",
            ))
            .font(body_font)
            .color(theme.text_secondary()),
        );
        card.add_space(18.0);
        // Tian UX：打开已有连接 → 本机终端 → +新建连接（主色仍是新建）。
        let row_h = theme
            .size_panel_header_row_h()
            .max(theme.size_control_btn_h())
            .max(36.0);
        let label_open = crate::i18n::tr(&ctx, "Open existing connection", "打开已有连接");
        let label_local = crate::i18n::tr(&ctx, "Local terminal", "本机终端");
        let label_new = crate::i18n::tr(&ctx, "New connection", "新建连接");
        let gap = 12.0;
        // 三个按钮宽度不等（`+新建`带图标），先按真实宽度量出整行，再补左侧留白。
        // `Layout::with_main_align` 在 left_to_right 布局里不参与排版，靠它居中会整行贴左。
        let row_w = (if has_saved_hosts {
            crate::ui::chrome::panel_action_button_size(&card, &theme, label_open).x + gap
        } else {
            0.0
        })
            + crate::ui::chrome::panel_action_button_size(&card, &theme, label_local).x
            + gap
            + crate::ui::chrome::panel_header_new_button_width(&card, &theme, label_new);
        let lead = ((card.available_width() - row_w) * 0.5).max(0.0);
        card.allocate_ui_with_layout(
            egui::vec2(card.available_width(), row_h + 4.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(lead);
                if has_saved_hosts
                    && crate::ui::chrome::panel_action_button(ui, &theme, label_open).clicked()
                {
                    // 「打开已有连接」直接展开左侧连接栏（并聚焦搜索框），不再另弹一层选主机的窗口。
                    self.focus_sidebar_connection_search(&ctx);
                }
                ui.add_space(gap);
                if crate::ui::chrome::panel_action_button(ui, &theme, label_local)
                    .clicked()
                {
                    self.open_local_shell_tab(&ctx);
                    self.collapse_connection_sidebar();
                }
                ui.add_space(gap);
                if crate::ui::chrome::panel_header_new_button_with_label(ui, &theme, label_new)
                    .clicked()
                {
                    self.dialog_flags.new_session = true;
                    self.sidebar_collapsed = false;
                    self.sidebar_user_dismissed_responsive = false;
                }
            },
        );
        card.add_space(12.0);
        card.label(
            egui::RichText::new(crate::i18n::tr(
                &ctx,
                "Tip: the local terminal needs no sign-in; a server only needs its address and credentials.",
                "提示：本机终端无需登录即可使用；连接服务器只需地址与账号。",
            ))
            .font(caption_font)
            .color(theme.text_tertiary()),
        );
    }
}

/// 主窗口布局 shell(`docs/product/LAYOUT.md`)
#[path = "workspace.rs"]
mod workspace;

#[path = "preferences_dialog.rs"]
mod preferences_dialog;

/// 工作区确认类模态窗(大文件上传 / 删会话 / 命令审计 / 关标签)
#[path = "app_workspace_confirm_modals.rs"]
mod workspace_confirm_modals;

/// 开源许可模态窗(关于 → 开源许可)
#[path = "app_licenses_modal.rs"]
mod licenses_modal;

#[path = "app_update.rs"]
mod update;

/// 新建 / 编辑会话共用的认证方式行
#[path = "session_auth_form.rs"]
mod session_auth_form;

/// 新建会话模态窗
#[path = "app_new_session_modal.rs"]
mod new_session_modal;

/// 应用菜单(终端 / 编辑 / 视图 / 工具 / 帮助)— 子模块可访问 `MistTermApp` 私有字段
#[path = "app_menu.rs"]
mod menu;

/// 唯一的启动崩溃提示窗（#190 的报告摘要 + 没有新 crash-*.log 的异常退出）。
#[path = "app_crash_notice.rs"]
mod crash_notice;

/// #335：空态「打开已有连接」主机选择弹层。
#[path = "app_open_existing_connection.rs"]
mod open_existing_connection;

/// 右 dock Foreground pass(gutter → 面板 → resize grip)
#[path = "app_workspace_foreground.rs"]
mod workspace_foreground;

/// 「用到终端」之后的提示：命令已经在输入行里，还没执行。
fn inserted_command_status_message(ctx: &egui::Context, cmd: &str) -> String {
    let first = cmd.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let preview = if first.chars().count() > 56 {
        let head: String = first.chars().take(56).collect();
        format!("{head}…")
    } else {
        first.to_string()
    };
    format!(
        "{} {preview}",
        crate::i18n::tr(
            ctx,
            "In the terminal, not run yet — check it, then press Enter:",
            "已放进终端，还没执行，检查后按回车：",
        )
    )
}

fn terminal_command_status_message(ctx: &egui::Context, cmd: &str) -> String {
    use crate::i18n::{language, UiLanguage};
    let lines: Vec<&str> = cmd.lines().filter(|l| !l.trim().is_empty()).collect();
    let first = lines.first().map(|l| l.trim()).unwrap_or("");
    let preview = if first.chars().count() > 56 {
        let head: String = first.chars().take(56).collect();
        format!("{head}…")
    } else {
        first.to_string()
    };
    match language(ctx) {
        UiLanguage::En if lines.len() > 1 => {
            format!("Sent to terminal ({} lines): {preview}", lines.len())
        }
        UiLanguage::En => format!("Sent to terminal: {preview}"),
        UiLanguage::Zh if lines.len() > 1 => {
            format!("已发送到终端（{} 行）：{preview}", lines.len())
        }
        UiLanguage::Zh => format!("已发送到终端：{preview}"),
    }
}
