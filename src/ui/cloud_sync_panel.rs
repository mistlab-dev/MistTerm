//! 云端同步 UI：账号主机列表、可选凭证信封、导出/导入包。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use crate::ui::file_dialog::FileDialog;

use crate::core::host_sync::{self, SyncKeyMaterial, SyncOutcome};
use crate::core::{
    AppSettings, AuditCategory, AuditEvent, AuditLogger, AuditOutcome, CloudSyncSettings,
    CredentialVault, FragmentManager, FragmentMergeReport, SessionManager, SortBy, TeamService,
};
use crate::core::team::{TeamFragmentCache, TeamState};
use crate::ui::team_ui::{paint_team_controls, TeamLoginForm, TeamUiAction};
use crate::i18n::{self, UiLanguage};
use crate::ui::credential_panel::CredentialPanel;
use crate::ui::chrome;
use crate::ui::layout_util;
use crate::ui::theme::{Theme, ThemeManager};

/// 导出/导入所需的本地路径与可变引用(由主窗口注入)
pub struct CloudSyncDeps<'a> {
    pub fragments_path: &'a PathBuf,
    pub sessions_path: &'a PathBuf,
    pub theme_path: &'a PathBuf,
    pub fragment_manager: &'a mut FragmentManager,
    pub theme_manager: &'a mut ThemeManager,
    pub session_manager: &'a mut SessionManager,
    pub credential_panel: &'a mut CredentialPanel,
    pub audit: Option<&'a AuditLogger>,
}

/// 同步面板(右侧栏)
pub struct CloudSyncPanel {
    pub open: bool,
    pub settings: CloudSyncSettings,
    pub message: String,
    /// 待宿主 `notify_error` 的失败文案。
    pending_toast_error: Option<String>,
    /// 从同步包导入片段时是否与现有条目按 id 合并(否则整库替换)
    pub merge_fragments_on_package_import: bool,
    pending_import_dir: Option<PathBuf>,
    /// 本帧 `SidePanel` 槽位(Central 之后 Foreground 重绘用)。
    last_panel_slot_rect: Option<egui::Rect>,
    passphrase_input: String,
    recovery_input: String,
    /// 刚生成、需要用户抄走的备用解锁码。本机另有 device_key 副本，云端没有。
    recovery_reveal: String,
    sync_rx: Option<Receiver<SyncOutcome>>,
    login_sync_armed: bool,
    last_auto_attempt: Option<Instant>,
}

impl CloudSyncPanel {
    pub fn new() -> Self {
        Self {
            open: false,
            settings: CloudSyncSettings::load(),
            message: String::new(),
            pending_toast_error: None,
            merge_fragments_on_package_import: true,
            pending_import_dir: None,
            last_panel_slot_rect: None,
            passphrase_input: String::new(),
            recovery_input: String::new(),
            recovery_reveal: String::new(),
            sync_rx: None,
            login_sync_armed: false,
            last_auto_attempt: None,
        }
    }

    pub fn arm_login_sync(&mut self) {
        self.login_sync_armed = true;
    }

    pub fn sync_in_flight(&self) -> bool {
        self.sync_rx.is_some()
    }

    pub fn should_start_auto(&self, logged_in: bool) -> bool {
        if !logged_in || self.sync_rx.is_some() {
            return false;
        }
        if !self.login_sync_armed && !self.auto_due() {
            return false;
        }
        self.settings.sync_host_metadata || self.settings.sync_credentials
    }

    pub fn mark_auto_started(&mut self) {
        self.login_sync_armed = false;
        self.last_auto_attempt = Some(Instant::now());
    }

    fn auto_due(&self) -> bool {
        let mins = self.settings.frequency_minutes;
        if mins == 0 {
            return false;
        }
        let wait = Duration::from_secs(u64::from(mins) * 60);
        if let Some(t) = self.last_auto_attempt {
            return t.elapsed() >= wait;
        }
        match self.settings.last_sync_unix {
            Some(ts) => chrono::Utc::now().timestamp().saturating_sub(ts) >= i64::from(mins) * 60,
            None => true,
        }
    }

    pub fn take_sync_receiver(&mut self) -> Option<Receiver<SyncOutcome>> {
        self.sync_rx.take()
    }

    pub fn restore_sync_receiver(&mut self, rx: Receiver<SyncOutcome>) {
        self.sync_rx = Some(rx);
    }

    pub fn set_sync_message(&mut self, msg: impl Into<String>) {
        self.message = msg.into();
    }

    pub fn note_sync_result(&mut self, message: String, is_error: bool) {
        if is_error {
            self.settings.mark_sync_err(message.clone());
            self.pending_toast_error = Some(message.clone());
        } else {
            self.settings.mark_sync_ok();
        }
        self.message = message;
    }

    pub fn spawn_account_sync(
        &mut self,
        sessions: &[crate::core::SessionConfig],
        vault: &[crate::core::Credential],
        api_base: &str,
        access_token: &str,
        user_id: &str,
        zh: bool,
    ) {
        if self.sync_rx.is_some() {
            return;
        }
        if access_token.is_empty() {
            self.message = if zh {
                "未登录。本机 SSH 不受影响；登录团队账号后才能云同步。".into()
            } else {
                "Not signed in. Local SSH is unchanged; sign in to the team account to sync.".into()
            };
            return;
        }
        let stored = SyncKeyMaterial::load().for_user(user_id);
        let passphrase = if self.passphrase_input.trim().is_empty() {
            stored.passphrase
        } else {
            self.passphrase_input.trim().to_string()
        };
        let recovery = if self.recovery_input.trim().is_empty() {
            stored.recovery_code
        } else {
            self.recovery_input.trim().to_string()
        };
        let req = host_sync::SyncRequest {
            api_base: api_base.to_string(),
            access_token: access_token.to_string(),
            user_id: user_id.to_string(),
            zh,
            sync_hosts: self.settings.sync_host_metadata,
            sync_credentials: self.settings.sync_credentials,
            passphrase,
            recovery_code: recovery,
            sessions: sessions.to_vec(),
            vault: vault.to_vec(),
            state: host_sync::HostSyncState::load_for_user(user_id),
            now: chrono::Utc::now().timestamp(),
        };
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(host_sync::run_account_sync(req));
        });
        self.sync_rx = Some(rx);
        self.message = if zh {
            "正在与云端同步…".into()
        } else {
            "Syncing with the cloud…".into()
        };
    }

    fn save_sync_passphrase(&mut self, user_id: &str, zh: bool) {
        let pass = self.passphrase_input.trim().to_string();
        if pass.is_empty() {
            self.push_toast_error(if zh {
                "请先输入加密密码。密码不会上传，云端只保存密文。".into()
            } else {
                "Enter the encryption password first. It is not uploaded; the cloud stores ciphertext only.".into()
            });
            return;
        }
        let mut key = SyncKeyMaterial::load().for_user(user_id);
        let rotated = !key.recovery_code.is_empty() && key.passphrase != pass;
        key.user_id = user_id.to_string();
        key.passphrase = pass;
        if key.recovery_code.is_empty() {
            key.recovery_code = host_sync::generate_recovery_code();
        }
        self.recovery_reveal = key.recovery_code.clone();
        key.save();
        self.message = if zh {
            if rotated {
                "加密密码已更新。备用解锁码未变；请保管下面的备用解锁码。云端解封不依赖本机密钥。".into()
            } else {
                "已保存加密密码，并生成备用解锁码。请立即抄下备用解锁码。两者都丢失后，云端凭证无法解开，本机数据不会被删。".into()
            }
        } else if rotated {
            "Encryption password updated. The backup unlock code is unchanged. Cloud unwrap does not use this machine's local key.".into()
        } else {
            "Encryption password saved and a backup unlock code generated. Copy the backup unlock code now. If both are lost, cloud credentials cannot be unwrapped. Local data is not deleted.".into()
        };
    }

    fn reveal_recovery_code(&mut self, user_id: &str, zh: bool) {
        let key = SyncKeyMaterial::load().for_user(user_id);
        if key.recovery_code.is_empty() {
            self.message = if zh {
                "还没有备用解锁码。先设置加密密码。".into()
            } else {
                "No backup unlock code yet. Set an encryption password first.".into()
            };
            return;
        }
        self.recovery_reveal = key.recovery_code;
        self.message = if zh {
            "备用解锁码只存在本机加密存储和你抄下的副本里，服务器没有。".into()
        } else {
            "The backup unlock code exists only in this machine's encrypted local store and in the copy you saved. The server does not have it.".into()
        };
    }

    fn current_passphrase(&self, user_id: &str) -> (String, String) {
        let stored = SyncKeyMaterial::load().for_user(user_id);
        let passphrase = if self.passphrase_input.trim().is_empty() {
            stored.passphrase
        } else {
            self.passphrase_input.trim().to_string()
        };
        let recovery = if self.recovery_input.trim().is_empty() {
            stored.recovery_code
        } else {
            self.recovery_input.trim().to_string()
        };
        (passphrase, recovery)
    }

    pub fn take_pending_toast_error(&mut self) -> Option<String> {
        self.pending_toast_error.take()
    }

    fn push_toast_error(&mut self, msg: String) {
        self.message = msg.clone();
        self.pending_toast_error = Some(msg);
    }

    fn save_settings(&mut self, lang: UiLanguage) {
        let loc = i18n::Locale::from(lang);
        match self.settings.save() {
            Ok(()) => self.message = loc.tr("Settings saved", "已保存设置").to_string(),
            Err(e) => {
                self.push_toast_error(format!(
                    "{}{}",
                    loc.tr("Save failed: ", "保存失败："),
                    e
                ));
            }
        }
    }

    fn paint_account_sync(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &Theme,
        lang: UiLanguage,
        deps: &mut CloudSyncDeps<'_>,
        team_service: &mut Option<&mut TeamService>,
    ) {
        let loc = i18n::Locale::from(lang);
        let zh = matches!(lang, UiLanguage::Zh);
        let user_id = team_service
            .as_ref()
            .and_then(|svc| svc.state.user.as_ref())
            .map(|u| u.id.clone())
            .unwrap_or_default();
        let logged_in = team_service
            .as_ref()
            .map(|svc| svc.is_logged_in())
            .unwrap_or(false);

        chrome::form_field_label(
            ui,
            theme,
            loc.tr("Account sync", "账号同步"),
        );
        chrome::settings_elevated_card(ui, theme, |ui| {
            chrome::form_checkbox(
                ui,
                theme,
                &mut self.settings.sync_host_metadata,
                loc.tr("Sync host list after sign-in", "登录后同步主机列表"),
            );
            // #418：egui 折行是自家启发式（CJK 逐字可断，U+2060 无效），改应用层
            // 预折行：词组原子 + 标点边界，超宽前插 \n。
            ui.label(
                chrome::rich_caption(
                    theme,
                    &cjk_wrap_lines(
                        ui,
                        theme,
                        loc.tr(
                            "Name, host, port, user, group, auth hint, and key path only. Passwords and private key files stay on this machine.",
                            "只同步名称、主机、端口、用户、分组、认证提示和密钥路径。密码和私钥文件留在本机。",
                        ),
                        CLOUD_SYNC_ZH_PHRASES,
                        ui.available_width(),
                    ),
                )
                .color(theme.color_form_hint()),
            );
            ui.add_space(theme.spacing_xs());
            chrome::form_checkbox(
                ui,
                theme,
                &mut self.settings.sync_credentials,
                loc.tr("Sync credentials (off by default)", "同步凭证（默认关闭）"),
            );
            paint_bullet_list(
                ui,
                theme,
                loc,
                &[
                    (
                        "Credentials are off by default. Turn this on only if you want them uploaded.",
                        "凭证默认不同步；只有你手动开启才会上传。",
                    ),
                    (
                        "When on, session passwords and vault secrets are sealed with your encryption password before upload. The server stores ciphertext only.",
                        "开启后，会话密码和凭证库秘密先用加密密码加封再上传，服务器只保存密文。",
                    ),
                    (
                        "Keep the encryption password and backup unlock code yourself. If both are lost, cloud credentials cannot be opened; local data is not deleted.",
                        "加密密码和备用解锁码由你自己保管。两者都丢失时，云端凭证打不开，本机数据不受影响。",
                    ),
                    (
                        "A wrong password is reported and never overwrites the cloud copy.",
                        "密码错误会提示，且不会覆盖云端副本。",
                    ),
                ],
            );
            egui::CollapsingHeader::new(loc.tr("Advanced", "高级"))
                .id_salt("cloud_sync_credentials_advanced")
                .show(ui, |ui| {
                    ui.label(
                        chrome::rich_caption(
                            theme,
                            &cjk_wrap_lines(
                                ui,
                                theme,
                                loc.tr(
                                    "Technical: sealed with Argon2id + AES-256-GCM; server stores ciphertext and a kdf hint. This machine's device key cannot unwrap another machine's envelope.",
                                    "技术细节：使用 Argon2id + AES-256-GCM 封存；服务器只存密文和密钥派生提示。本机密钥不能解开另一台机器的信封。",
                                ),
                                CLOUD_SYNC_ZH_PHRASES,
                                ui.available_width(),
                            ),
                        )
                        .color(theme.color_form_hint()),
                    );
                });
            ui.add_space(theme.spacing_xs());
            chrome::form_field_label(ui, theme, loc.tr("Encryption password", "加密密码"));
            chrome::form_singleline_field(
                ui,
                theme,
                egui::Id::unique("mistterm_sync_passphrase"),
                &mut self.passphrase_input,
                loc.tr("Not uploaded", "不会上传"),
                ui.available_width(),
                true,
            );
            ui.add_space(theme.spacing_xs());
            chrome::form_field_label(ui, theme, loc.tr("Backup unlock code", "备用解锁码"));
            chrome::form_singleline_field(
                ui,
                theme,
                egui::Id::unique("mistterm_sync_recovery"),
                &mut self.recovery_input,
                loc.tr("Optional, to unwrap", "可选，用于解封"),
                ui.available_width(),
                false,
            );
            if !logged_in {
                ui.label(
                    chrome::rich_caption(
                        theme,
                        &cjk_wrap_lines(
                            ui,
                            theme,
                            loc.tr(
                                "Sign in above to sync. Local SSH keeps working.",
                                "先在上方登录再同步。未登录时本机 SSH 保持原样。",
                            ),
                            CLOUD_SYNC_ZH_PHRASES,
                            ui.available_width(),
                        ),
                    )
                    .color(theme.color_form_hint()),
                );
            }
            ui.add_space(theme.spacing_sm());
            let gap = theme.spacing_sm();
            let half = ((ui.available_width() - gap) / 2.0).max(theme.size_control_btn_min_w());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                if chrome::panel_action_button_with_icon_ex_min_w(
                    ui,
                    theme,
                    crate::ui::icons::IconId::Check,
                    loc.tr("Save password", "保存密码"),
                    true,
                    half,
                )
                .clicked()
                {
                    self.save_sync_passphrase(&user_id, zh);
                    let _ = self.settings.save();
                }
                if chrome::panel_action_primary_button_with_icon_ex_min_w(
                    ui,
                    theme,
                    crate::ui::icons::IconId::Cloud,
                    loc.tr("Sync now", "立即同步"),
                    true,
                    half,
                )
                .clicked()
                {
                    let _ = self.settings.save();
                    if let Some(service) = team_service.as_mut() {
                        if !service.is_logged_in() {
                            self.set_sync_message(if zh {
                                "未登录。本机 SSH 不受影响；登录团队账号后才能云同步。"
                            } else {
                                "Not signed in. Local SSH is unchanged; sign in to the team account to sync."
                            });
                        } else {
                            match service.access_token_for_api() {
                                Ok(token) => {
                                    let uid = service
                                        .state
                                        .user
                                        .as_ref()
                                        .map(|u| u.id.clone())
                                        .unwrap_or_default();
                                    let api = service.api_base();
                                    let sessions = deps.session_manager.list_sessions().to_vec();
                                    let vault = deps.credential_panel.vault().list();
                                    self.spawn_account_sync(
                                        &sessions, &vault, &api, &token, &uid, zh,
                                    );
                                }
                                Err(e) => self.push_toast_error(e),
                            }
                        }
                    }
                }
            });
            ui.add_space(theme.spacing_xs());
            if chrome::panel_action_button_with_icon_ex_min_w(
                ui,
                theme,
                crate::ui::icons::IconId::Key,
                loc.tr("Show backup unlock code", "显示备用解锁码"),
                true,
                ui.available_width(),
            )
            .clicked()
            {
                self.reveal_recovery_code(&user_id, zh);
            }
            if !self.recovery_reveal.is_empty() {
                ui.add_space(theme.spacing_xs());
                ui.label(
                    chrome::rich_caption(theme, &self.recovery_reveal)
                        .strong()
                        .color(theme.accent_color()),
                );
                ui.label(
                    chrome::rich_caption(
                        theme,
                        &cjk_wrap_lines(
                            ui,
                            theme,
                            loc.tr(
                                "Copy this backup unlock code and store it outside this machine.",
                                "请抄下备用解锁码，并保管在这台机器之外。",
                            ),
                            CLOUD_SYNC_ZH_PHRASES,
                            ui.available_width(),
                        ),
                    )
                    .color(theme.red_color()),
                );
            }
            if self.sync_in_flight() {
                ui.label(chrome::rich_caption(
                    theme,
                    loc.tr("Sync in progress…", "同步进行中…"),
                ));
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        });
    }

    fn paint_capability_banner(ui: &mut egui::Ui, theme: &Theme, lang: UiLanguage) {
        let loc = i18n::Locale::from(lang);
        chrome::form_field_label(ui, theme, loc.tr("Local pack", "本地同步包"));
        chrome::settings_elevated_card(ui, theme, |ui| {
            ui.label(
                chrome::rich_caption(theme, loc.tr("Ready", "当前可用"))
                    .strong()
                    .color(theme.green_color()),
            );
            paint_bullet_list(
                ui,
                theme,
                loc,
                &[
                    (
                        "Sync the host list after sign-in.",
                        "登录后同步主机列表。",
                    ),
                    (
                        "Optional end-to-end credential sync.",
                        "凭证可选端到端同步。",
                    ),
                    (
                        "Encrypted export/import pack.",
                        "加密导出/导入同步包。",
                    ),
                    (
                        "Local SSH works without an account; team tokens are never exported.",
                        "未登录时本机 SSH 与原来一样；同步包不含团队登录令牌。",
                    ),
                ],
            );
        });
    }

    /// #424：操作行三枚按钮抽成辅助函数（等分 / 两行两种布局复用）。
    /// `w3 = f32::MAX` 表示该枚不在此行（两行布局的第二行独占）。
    fn cloud_sync_action_buttons_row(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        lang: UiLanguage,
        deps: &mut CloudSyncDeps<'_>,
        user_id: &str,
        team_logged_in: bool,
        team_service: &mut Option<&mut TeamService>,
        w1: f32,
        w2: f32,
        w3: f32,
    ) {
        let loc = i18n::Locale::from(lang);
        if chrome::panel_action_button_with_icon_ex_min_w(
            ui,
            theme,
            crate::ui::icons::IconId::Check,
            loc.tr("Save selection & interval", "保存勾选与间隔"),
            true,
            w1,
        )
        .on_hover_text(loc.tr("Save selection & interval", "保存勾选与间隔"))
        .clicked()
        {
            self.save_settings(lang);
        }
        if chrome::panel_action_primary_button_with_icon_ex_min_w(
            ui,
            theme,
            crate::ui::icons::IconId::Upload,
            loc.tr("Export sync pack…", "导出同步包…"),
            true,
            w2,
        )
        .on_hover_text(loc.tr("Export sync pack…", "导出同步包…"))
        .clicked()
        {
            self.run_export(deps, lang, user_id);
        }
        if w3 != f32::MAX {
            self.cloud_sync_action_import_button(
                ui, theme, lang, deps, team_logged_in, team_service, w3,
            );
        }
    }

    fn cloud_sync_action_import_button(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        lang: UiLanguage,
        deps: &mut CloudSyncDeps<'_>,
        team_logged_in: bool,
        team_service: &mut Option<&mut TeamService>,
        min_w: f32,
    ) {
        let loc = i18n::Locale::from(lang);
        if chrome::panel_action_button_with_icon_ex_min_w(
            ui,
            theme,
            crate::ui::icons::IconId::Package,
            loc.tr("Import from sync pack…", "从同步包导入…"),
            team_logged_in,
            min_w,
        )
        .on_hover_text(loc.tr("Import from sync pack…", "从同步包导入…"))
        .clicked()
        {
            self.pick_import_folder(deps, lang, team_service);
        }
    }

    fn paint_sync_status(ui: &mut egui::Ui, theme: &Theme, settings: &CloudSyncSettings, lang: UiLanguage) {
        let loc = i18n::Locale::from(lang);
        if let Some(ts) = settings.last_sync_unix {
            let t = chrono::DateTime::from_timestamp(ts, 0)
                .map(|x| x.format("%Y-%m-%d %H:%M").to_string())
                .unwrap_or_else(|| "—".to_string());
            ui.label(chrome::rich_caption(
                theme,
                &format!(
                    "{}{}",
                    loc.tr("Last action: ", "最近操作："),
                    t
                ),
            ));
        } else {
            ui.label(chrome::rich_caption(
                theme,
                loc.tr("Last action: none yet", "最近操作：尚未记录"),
            ));
        }
        if !settings.last_error.is_empty() {
            ui.label(
                chrome::rich_caption(theme, &settings.last_error).color(theme.red_color()),
            );
        }
    }

    fn package_requires_import_confirm(dir: &Path, settings: &CloudSyncSettings) -> bool {
        let sessions = dir.join("sessions.json");
        let hosts = dir.join(host_sync::EXPORT_HOSTS_FILE);
        let credentials = dir.join("credentials.json");
        let envelope = dir.join(host_sync::EXPORT_CREDS_FILE);
        (settings.sync_sessions && (sessions.exists() || hosts.exists()))
            || (settings.sync_credentials && (credentials.exists() || envelope.exists()))
    }

    fn run_export(&mut self, deps: &CloudSyncDeps<'_>, lang: UiLanguage, user_id: &str) {
        let loc = i18n::Locale::from(lang);
        let Some(parent) = FileDialog::new()
            .set_title(loc.tr(
                "Choose export folder",
                "选择导出目录",
            ))
            .pick_folder()
        else {
            return;
        };

        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
        let dest = parent.join(format!("mistterm-sync-{}", stamp));
        if let Err(e) = fs::create_dir_all(&dest) {
            let msg = format!(
                "{}{}",
                loc.tr("Create folder failed: ", "创建目录失败："),
                e
            );
            self.settings.mark_sync_err(msg.clone());
            self.push_toast_error(msg);
            return;
        }

        let mut err: Option<String> = None;
        let mut wrote: Vec<String> = Vec::new();

        if self.settings.sync_fragments && deps.fragments_path.exists() {
            match fs::copy(deps.fragments_path, dest.join("fragments.json")) {
                Ok(_) => wrote.push("fragments.json".into()),
                Err(e) => {
                    err = Some(match lang {
                        UiLanguage::En => format!("fragments.json: {e}"),
                        UiLanguage::Zh => format!("fragments.json：{e}"),
                    });
                }
            }
        }

        if err.is_none() && self.settings.sync_sessions && deps.sessions_path.exists() {
            match fs::copy(deps.sessions_path, dest.join("sessions.json")) {
                Ok(_) => wrote.push("sessions.json".into()),
                Err(e) => {
                    err = Some(match lang {
                        UiLanguage::En => format!("sessions.json: {e}"),
                        UiLanguage::Zh => format!("sessions.json：{e}"),
                    });
                }
            }
        }

        if err.is_none() && self.settings.sync_themes && deps.theme_path.exists() {
            match fs::copy(deps.theme_path, dest.join("theme.json")) {
                Ok(_) => wrote.push("theme.json".into()),
                Err(e) => {
                    err = Some(match lang {
                        UiLanguage::En => format!("theme.json: {e}"),
                        UiLanguage::Zh => format!("theme.json：{e}"),
                    });
                }
            }
        }

        if err.is_none() && self.settings.sync_shortcuts {
            let settings_path = AppSettings::default_path();
            if settings_path.exists() {
                match fs::copy(&settings_path, dest.join("settings_snapshot.json")) {
                    Ok(_) => wrote.push("settings_snapshot.json".into()),
                    Err(e) => {
                        err = Some(format!("settings_snapshot.json：{}", e));
                    }
                }
            }
        }

        if err.is_none() && self.settings.sync_team_config {
            let team_state = TeamState::config_path();
            if team_state.exists() {
                match fs::copy(&team_state, dest.join("team_state.json")) {
                    Ok(_) => wrote.push("team_state.json".into()),
                    Err(e) => err = Some(format!("team_state.json：{}", e)),
                }
            }
            let team_frag = TeamFragmentCache::cache_path();
            if err.is_none() && team_frag.exists() {
                match fs::copy(&team_frag, dest.join("team_fragments_cache.json")) {
                    Ok(_) => wrote.push("team_fragments_cache.json".into()),
                    Err(e) => err = Some(format!("team_fragments_cache.json：{}", e)),
                }
            }
        }

        if err.is_none() && (self.settings.sync_sessions || self.settings.sync_credentials) {
            let (passphrase, recovery) = self.current_passphrase(user_id);
            let zh = matches!(lang, UiLanguage::Zh);
            match host_sync::write_export_files(
                &dest,
                deps.session_manager.list_sessions(),
                &deps.credential_panel.vault().list(),
                self.settings.sync_credentials,
                &passphrase,
                &recovery,
                zh,
            ) {
                Ok(files) => wrote.extend(files),
                Err(e) => err = Some(e),
            }
        }

        if let Ok(s) = serde_json::to_string_pretty(&self.settings) {
            if fs::write(dest.join("cloud_sync_snapshot.json"), s).is_ok() {
                wrote.push("cloud_sync_snapshot.json".into());
            }
        }

        if let Some(e) = err {
            self.settings.mark_sync_err(e.clone());
            self.push_toast_error(e);
        } else {
            self.settings.mark_sync_ok();
            if let Some(audit) = deps.audit {
                audit.record(
                    AuditEvent::new(
                        AuditCategory::Config,
                        "cloud_sync.export",
                        AuditOutcome::Success,
                    )
                    .with_detail(serde_json::json!({
                        "dest": dest.display().to_string(),
                        "files": wrote,
                    })),
                );
            }
            let preview = if wrote.is_empty() {
                loc.tr(
                    "(Nothing selected to export or sources missing)",
                    "（未勾选可导出项或源文件缺失）",
                )
                .to_string()
            } else {
                wrote.join(match lang {
                    UiLanguage::En => ", ",
                    UiLanguage::Zh => "、",
                })
            };
            self.message = match lang {
                UiLanguage::En => format!(
                    "Exported to {}\nIncluded: {}",
                    dest.display(),
                    preview
                ),
                UiLanguage::Zh => format!(
                    "已导出到 {}\n包含：{}",
                    dest.display(),
                    preview
                ),
            };
        }
    }

    fn pick_import_folder(
        &mut self,
        deps: &mut CloudSyncDeps<'_>,
        lang: UiLanguage,
        team_service: &mut Option<&mut TeamService>,
    ) {
        let loc = i18n::Locale::from(lang);
        let Some(dir) = FileDialog::new()
            .set_title(loc.tr(
                "Choose sync pack folder (fragments.json, sessions.json, …)",
                "选择同步包目录(含 fragments.json、sessions.json 等)",
            ))
            .pick_folder()
        else {
            return;
        };
        if Self::package_requires_import_confirm(&dir, &self.settings) {
            self.pending_import_dir = Some(dir);
            self.message = loc
                .tr(
                    "Sync pack chosen. If sessions or credentials will be overwritten, confirm below.",
                    "已选择同步包。若勾选覆盖会话或凭证库，请先确认后继续。",
                )
                .to_string();
        } else {
            self.message = self.perform_import_package(&dir, deps, lang, team_service);
        }
    }

    fn perform_import_package(
        &mut self,
        dir: &Path,
        deps: &mut CloudSyncDeps<'_>,
        lang: UiLanguage,
        team_service: &mut Option<&mut TeamService>,
    ) -> String {
        let merge_fragments = self.merge_fragments_on_package_import;
        let user_id = team_service
            .as_ref()
            .and_then(|svc| svc.state.user.as_ref())
            .map(|u| u.id.clone())
            .unwrap_or_default();
        let (passphrase, recovery) = self.current_passphrase(&user_id);
        let zh = matches!(lang, UiLanguage::Zh);
        let settings = &mut self.settings;
        let loc = i18n::Locale::from(lang);
        let mut parts = Vec::<String>::new();

        let frag_src = dir.join("fragments.json");
        if settings.sync_fragments && frag_src.exists() {
            match FragmentManager::import_from_json_path(
                &frag_src,
                merge_fragments,
                deps.fragment_manager,
            ) {
                Ok(FragmentMergeReport {
                    added,
                    skipped_duplicate_id,
                }) => {
                    if merge_fragments {
                        deps.fragment_manager.sort(SortBy::UsageCount);
                    }
                    if deps.fragment_manager.save(deps.fragments_path).is_ok() {
                        if merge_fragments {
                            parts.push(match lang {
                                UiLanguage::En => format!(
                                    "Fragments: added {added}, skipped duplicate id {skipped_duplicate_id}"
                                ),
                                UiLanguage::Zh => format!(
                                    "命令片段：新增 {added}，跳过已有 id {skipped_duplicate_id}"
                                ),
                            });
                        } else {
                            parts.push(match lang {
                                UiLanguage::En => format!("Fragments: replaced with {added} entries"),
                                UiLanguage::Zh => format!("命令片段：已替换为 {added} 条"),
                            });
                        }
                    } else {
                        return match lang {
                            UiLanguage::En => format!("Write {} failed", deps.fragments_path.display()),
                            UiLanguage::Zh => format!("写入 {} 失败", deps.fragments_path.display()),
                        };
                    }
                }
                Err(e) => {
                    return format!(
                        "{}{}",
                        loc.tr("Failed to read fragments: ", "读取 fragments 失败："),
                        e
                    );
                }
            }
        }

        let hosts_src = dir.join(host_sync::EXPORT_HOSTS_FILE);
        let mut imported_portable_hosts = false;
        let mut imported_portable_creds = false;
        if settings.sync_sessions && hosts_src.exists() {
            match host_sync::import_portable_pack(
                dir,
                deps.session_manager.list_sessions(),
                &deps.credential_panel.vault().list(),
                &passphrase,
                &recovery,
                settings.sync_credentials,
                zh,
            ) {
                Ok(imported) => {
                    let note = host_sync::format_notes(&imported.notes, zh);
                    deps.session_manager.replace_sessions(imported.sessions);
                    if let Some(entries) = imported.vault {
                        if let Err(e) = deps.credential_panel.vault_mut().replace_all(entries) {
                            return format!(
                                "{}{e}",
                                loc.tr("Import credentials failed: ", "导入 credentials 失败：")
                            );
                        }
                        imported_portable_creds = true;
                        parts.push(
                            loc.tr(
                                "Credentials: unwrapped with the pack encryption password",
                                "凭证：已用加密密码从导出包解封",
                            )
                            .to_string(),
                        );
                    }
                    imported_portable_hosts = true;
                    let mut line = loc
                        .tr(
                            "Hosts: merged from the pack (passwords unchanged unless the pack included credentials)",
                            "主机：已从同步包合并（未含凭证时保留本机密码）",
                        )
                        .to_string();
                    if !note.is_empty() {
                        line.push('\n');
                        line.push_str(&note);
                    }
                    parts.push(line);
                }
                Err(e) => return e,
            }
        }

        let sessions_src = dir.join("sessions.json");
        if settings.sync_sessions && !imported_portable_hosts && sessions_src.exists() {
            match deps
                .session_manager
                .import_sessions_from_file_path(&sessions_src)
            {
                Ok(()) => {
                    parts.push(
                        loc.tr("Sessions: restored from pack", "会话：已从包还原")
                            .to_string(),
                    );
                }
                Err(e) => {
                    return format!(
                        "{}{}",
                        loc.tr("Import sessions failed: ", "导入 sessions 失败："),
                        e
                    );
                }
            }
        }

        let theme_src = dir.join("theme.json");
        if settings.sync_themes && theme_src.exists() {
            if let Ok(txt) = fs::read_to_string(&theme_src) {
                if let Ok(tm) = serde_json::from_str::<ThemeManager>(&txt) {
                    *deps.theme_manager = tm;
                    deps.theme_manager.save();
                    parts.push(
                        loc.tr("Theme: restored from pack", "主题：已从包还原")
                            .to_string(),
                    );
                }
            }
        }

        let settings_src = dir.join("settings_snapshot.json");
        if settings.sync_shortcuts && settings_src.exists() {
            match fs::copy(&settings_src, AppSettings::default_path()) {
                Ok(_) => {
                    parts.push(
                        loc.tr(
                            "Settings: restored from pack (restart may be needed for some options)",
                            "偏好设置：已从包还原（部分选项可能需重启生效）",
                        )
                        .to_string(),
                    );
                }
                Err(e) => {
                    return format!(
                        "{}{}",
                        loc.tr("Import settings failed: ", "导入 settings 失败："),
                        e
                    );
                }
            }
        }

        let team_state_src = dir.join("team_state.json");
        if settings.sync_team_config && team_state_src.exists() {
            match fs::copy(&team_state_src, TeamState::config_path()) {
                Ok(_) => {
                    if let Some(svc) = team_service.as_mut() {
                        svc.state = TeamState::load();
                    }
                    parts.push(
                        loc.tr("Team state: restored (tokens not in pack)", "团队状态：已还原（包内不含令牌）")
                            .to_string(),
                    );
                }
                Err(e) => {
                    return format!(
                        "{}{}",
                        loc.tr("Import team_state failed: ", "导入 team_state 失败："),
                        e
                    );
                }
            }
        }

        let team_frag_src = dir.join("team_fragments_cache.json");
        if settings.sync_team_config && team_frag_src.exists() {
            match fs::copy(&team_frag_src, TeamFragmentCache::cache_path()) {
                Ok(_) => parts.push(
                    loc.tr("Team fragments cache: restored", "团队片段缓存：已还原")
                        .to_string(),
                ),
                Err(e) => {
                    return format!(
                        "{}{}",
                        loc.tr("Import team_fragments_cache failed: ", "导入团队片段缓存失败："),
                        e
                    );
                }
            }
        }

        let credentials_src = dir.join("credentials.json");
        if settings.sync_credentials && !imported_portable_creds && credentials_src.exists() {
            match CredentialVault::restore_from_file_into_default_location(&credentials_src) {
                Ok(()) => {
                    deps.credential_panel.reload_after_external_file_replace();
                    parts.push(
                        loc.tr(
                            "Credentials: overwritten; sidebar cache refreshed",
                            "凭证库：已从包覆盖并刷新侧栏缓存",
                        )
                        .to_string(),
                    );
                }
                Err(e) => {
                    return format!(
                        "{}{}",
                        loc.tr("Import credentials failed: ", "导入 credentials 失败："),
                        e
                    );
                }
            }
        }

        if parts.is_empty() {
            let _ = settings.save();
            return loc
                .tr(
                    "Nothing importable here (enable items and ensure files exist)",
                    "所选目录无可导入项（请勾选同步项且包内需含对应文件）",
                )
                .to_string();
        }

        settings.record_manual_import_ok();
        if let Some(audit) = deps.audit {
            audit.record(
                AuditEvent::new(
                    AuditCategory::Config,
                    "cloud_sync.import",
                    AuditOutcome::Success,
                )
                .with_detail(serde_json::json!({
                    "dir": dir.display().to_string(),
                    "summary": parts,
                })),
            );
        }
        parts.join(" · ")
    }

    /// 仅占右栏布局槽(正文在 Central 之后 [`show_foreground_panel`] 绘制)。
    #[inline]
    pub(crate) fn last_panel_slot_rect(&self) -> Option<egui::Rect> {
        self.last_panel_slot_rect
    }

    pub fn show_side_panel(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        theme: &Theme,
        right_dock_outer_left: &mut Option<f32>,
        dock_col_w: f32,
    ) {
        if !self.open {
            self.last_panel_slot_rect = None;
            return;
        }

        let (def_w, min_w, max_w) =
            crate::ui::layout_util::right_dock_resize_bounds(dock_col_w);
        let panel = egui::Panel::right("cloud_sync_panel")
            .default_size(def_w)
            .min_size(min_w)
            .max_size(max_w)
            .resizable(true)
            .frame(crate::ui::chrome::right_dock_placeholder_frame(theme))
            .show(ui, |ui| {
                let h = ui.available_height().max(1.0);
                let w = ui.available_width().max(1.0);
                ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
            });
        let dock_inset = theme.spacing_right_dock_screen_inset();
        // #287: egui 0.37 Panel::show still returns InnerResponse; prefer response.rect.
        // PanelState is keyed by parent_scope.with(salt), not Id::unique (see side_panel_state_rect).
        let slot = layout_util::side_panel_place_slot(ctx, &panel.response, dock_col_w, dock_inset);
        crate::ui::chrome::paint_right_dock_slot_gap(ctx, theme, slot);
        self.last_panel_slot_rect = Some(slot);
        if let Some(slot) = self.last_panel_slot_rect {
            layout_util::record_right_dock_panel_rect(&slot, right_dock_outer_left);
        }
        let _ = theme;
    }

    /// Central 之后绘制云端同步正文(避免被 CentralPanel 盖住)。
    pub fn show_foreground_panel(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        deps: &mut CloudSyncDeps<'_>,
        close_panel: &mut bool,
        mut team_service: Option<&mut TeamService>,
        mut team_form: Option<&mut TeamLoginForm>,
        mut app_settings: Option<&mut AppSettings>,
    ) -> TeamUiAction {
        if !self.open {
            return TeamUiAction::None;
        }

        let mut team_action = TeamUiAction::None;

        let screen = ctx.content_rect();
        let dock_inset = theme.spacing_right_dock_screen_inset();
        let Some(slot) = layout_util::right_dock_foreground_slot(
            self.last_panel_slot_rect,
            ctx,
            "cloud_sync_panel",
            layout_util::SidePanelProfile::Standard,
            None,
            dock_inset,
        ) else {
            return team_action;
        };
        let geom = chrome::prepare_right_dock_foreground_geom(slot, screen, theme);
        let layer_id = chrome::right_dock_foreground_layer_id("mistterm_cloud_sync_fg");
        chrome::paint_right_dock_foreground_shell(ctx, layer_id, geom.paint, theme);
        chrome::show_right_dock_foreground_body(
            "mistterm_cloud_sync_fg",
            ctx,
            theme,
            &geom,
            layout_util::SidePanelProfile::Standard,
            |ui, _body_w| {
                let lang = i18n::language(ctx);
                let loc = i18n::Locale::from(lang);
                let panel_w = ui.available_width();
                ui.set_max_width(panel_w);
                let mut header_closed = false;
                theme.frame_right_dock_header_band().show(ui, |ui| {
                    header_closed = chrome::dock_panel_title_close_only(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Cloud,
                        i18n::tr(ctx, "Cloud Sync", "云端同步"),
                        i18n::tr(ctx, "Close Cloud Sync", "关闭云端同步"),
                    );
                });
                if header_closed {
                    *close_panel = true;
                }
                chrome::right_dock_header_divider(ui, theme);

                let cloud_scroll_h = layout_util::scroll_area_fill_height(ui, 8.0);
                egui::ScrollArea::vertical()
                    .id_salt("cloud_sync_panel_scroll")
                    .auto_shrink([false, true])
                    .max_height(cloud_scroll_h)
                    .show(ui, |ui| {
                        let content_w = layout_util::set_width_to_available(ui);
                        ui.set_min_width(content_w);
                        ui.spacing_mut().item_spacing.y = 0.0;

                        Self::paint_capability_banner(ui, theme, lang);

                        if let Some(service) = team_service.as_mut() {
                            if let Some(form) = team_form.as_mut() {
                                if let Some(settings) = app_settings.as_mut() {
                                    chrome::form_field_label(
                                        ui,
                                        theme,
                                        i18n::tr(ctx, "Team account", "团队账户"),
                                    );
                                    chrome::settings_elevated_card(ui, theme, |ui| {
                                        let action = paint_team_controls(
                                            ui,
                                            ctx,
                                            theme,
                                            service,
                                            form,
                                            deps.audit,
                                            content_w
                                                - theme.spacing_search_input_x().max(14.0) * 2.0,
                                            "cloud_sync_team",
                                        );
                                        if action != TeamUiAction::None {
                                            team_action = action;
                                        }
                                        if matches!(action, TeamUiAction::LoggedOut) {
                                            let _ = settings.save();
                                        }
                                    });
                                }
                            }
                        }

                        self.paint_account_sync(ui, ctx, theme, lang, deps, &mut team_service);

                        chrome::form_field_label(
                            ui,
                            theme,
                            i18n::tr(ctx, "Pack contents", "包内包含项"),
                        );
                        chrome::settings_elevated_card(ui, theme, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if chrome::panel_action_icon_button(
                                    ui,
                                    theme,
                                    crate::ui::icons::IconId::Check,
                                    i18n::tr(ctx, "Select all", "全选"),
                                )
                                .clicked()
                                {
                                    self.settings.sync_sessions = true;
                                    self.settings.sync_fragments = true;
                                    self.settings.sync_themes = true;
                                    self.settings.sync_credentials = true;
                                    self.settings.sync_shortcuts = true;
                                    self.settings.sync_team_config = true;
                                }
                                if chrome::panel_action_icon_button(
                                    ui,
                                    theme,
                                    crate::ui::icons::IconId::Server,
                                    i18n::tr(ctx, "Core only", "仅核心"),
                                )
                                .clicked()
                                {
                                    self.settings.sync_sessions = true;
                                    self.settings.sync_fragments = true;
                                    self.settings.sync_themes = true;
                                    self.settings.sync_credentials = false;
                                    self.settings.sync_shortcuts = false;
                                    self.settings.sync_team_config = false;
                                }
                                if chrome::panel_action_icon_button(
                                    ui,
                                    theme,
                                    crate::ui::icons::IconId::Trash,
                                    i18n::tr(ctx, "Clear", "清空"),
                                )
                                .clicked()
                                {
                                    self.settings.sync_sessions = false;
                                    self.settings.sync_fragments = false;
                                    self.settings.sync_themes = false;
                                    self.settings.sync_credentials = false;
                                    self.settings.sync_shortcuts = false;
                                    self.settings.sync_team_config = false;
                                }
                            });
                            ui.add_space(theme.spacing_xs());
                            ui.columns(2, |cols| {
                                chrome::form_checkbox(
                                    &mut cols[0],
                                    theme,
                                    &mut self.settings.sync_sessions,
                                    loc.tr("Sessions", "会话"),
                                );
                                chrome::form_checkbox(
                                    &mut cols[1],
                                    theme,
                                    &mut self.settings.sync_fragments,
                                    loc.tr("Fragments", "命令片段"),
                                );
                                chrome::form_checkbox(
                                    &mut cols[0],
                                    theme,
                                    &mut self.settings.sync_themes,
                                    loc.tr("Themes", "主题"),
                                );
                                chrome::form_checkbox(
                                    &mut cols[1],
                                    theme,
                                    &mut self.settings.sync_credentials,
                                    loc.tr("Credentials", "凭证库"),
                                );
                                chrome::form_checkbox(
                                    &mut cols[0],
                                    theme,
                                    &mut self.settings.sync_shortcuts,
                                    loc.tr(
                                        "Preferences",
                                        "偏好设置",
                                    ),
                                );
                                chrome::form_checkbox(
                                    &mut cols[1],
                                    theme,
                                    &mut self.settings.sync_team_config,
                                    loc.tr("Team config", "团队配置"),
                                );
                                // #317: 「团队配置（不含令牌）」在窄栏折行时复选框会贴到
                                // 第二行残字旁。主标签缩短，「不含令牌」作行内旁注，
                                // 复选框与其它项保持同列对齐；不改同步语义。
                                cols[1].horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = theme.spacing_xs();
                                    ui.label(chrome::rich_caption(
                                        theme,
                                        loc.tr("no tokens", "不含令牌"),
                                    ));
                                });
                            });
                            chrome::settings_row_divider(ui, theme);
                            paint_bullet_list(
                                ui,
                                theme,
                                loc,
                                &[
                                    (
                                        "Hosts are exported without passwords or private key files.",
                                        "主机会导出，不含密码和私钥文件。",
                                    ),
                                    (
                                        "Credentials, if checked, are sealed with the encryption password—not this machine's local key.",
                                        "勾选凭证时用加密密码加封，不用本机密钥。",
                                    ),
                                ],
                            );
                        });

                        chrome::form_field_label(
                            ui,
                            theme,
                            loc.tr("Schedule & import", "间隔与导入"),
                        );
                        chrome::settings_elevated_card(ui, theme, |ui| {
                            chrome::form_control_row(ui, theme, |ui| {
                                chrome::form_inline_label(
                                    ui,
                                    theme,
                                    loc.tr("Every (min)", "每隔（分钟）"),
                                );
                                chrome::form_u32_stepper(
                                    ui,
                                    theme,
                                    egui::Id::unique("cloud_sync_freq_min"),
                                    &mut self.settings.frequency_minutes,
                                    0..=24 * 60,
                                    5,
                                );
                                ui.label(chrome::rich_caption(
                                    theme,
                                    loc.tr("0 = manual only", "填 0 表示仅手动同步"),
                                ));
                            });
                            paint_bullet_list(
                                ui,
                                theme,
                                loc,
                                &[
                                    (
                                        "Interval applies to host-list and team-fragment sync while signed in.",
                                        "登录后，间隔用于主机列表同步和团队片段同步。",
                                    ),
                                    (
                                        "0 = manual only; export/import always stays manual.",
                                        "填 0 表示仅手动；导出/导入始终手动。",
                                    ),
                                ],
                            );
                            chrome::settings_row_divider(ui, theme);
                            chrome::form_checkbox(
                                ui,
                                theme,
                                &mut self.merge_fragments_on_package_import,
                                loc.tr(
                                    "Merge with existing library (skip entries already present)",
                                    "与现有库合并，跳过已有条目",
                                ),
                            );
                            ui.label(
                                chrome::rich_caption(
                                    theme,
                                    &cjk_wrap_lines(
                                        ui,
                                        theme,
                                        loc.tr(
                                            "When off, the whole library is replaced. Session/credential import may overwrite local files.",
                                            "关闭上项则整库替换。会话/凭证导入可能覆盖本机文件。",
                                        ),
                                        CLOUD_SYNC_ZH_PHRASES,
                                        ui.available_width(),
                                    ),
                                )
                                .color(theme.color_form_hint()),
                            );
                        });

                        chrome::form_field_label(
                            ui,
                            theme,
                            loc.tr("Actions", "操作"),
                        );
                        chrome::settings_elevated_card(ui, theme, |ui| {
                            Self::paint_sync_status(ui, theme, &self.settings, lang);
                            chrome::settings_row_divider(ui, theme);
                            // 三枚操作按钮通栏等分同一行。
                            // #424 复验跟进：等分 thirds 只对「natural 宽 ≤ third」成立；
                            // 「从同步包导入…」natural 宽超出等分时整行溢出，第三枚被
                            // dock 右边界裁掉。改为先量三枚 natural 总宽：放得下就等分，
                            // 放不下拆两行（前两枚一行，导入按钮独占一行完整可见）。
                            let gap = theme.spacing_sm();
                            let natural = |label: &str, icon: bool| -> f32 {
                                let text_w = ui
                                    .painter()
                                    .layout_no_wrap(
                                        label.to_owned(),
                                        crate::platform::ui_font_id(theme.font_size_control_btn()),
                                        theme.text_primary(),
                                    )
                                    .size()
                                    .x;
                                text_w
                                    + if icon { theme.size_icon_glyph() + 4.0 } else { 0.0 }
                                    + 2.0 * theme.spacing_control_btn_pad_x()
                            };
                            let n1 = natural(&loc.tr("Save selection & interval", "保存勾选与间隔"), true);
                            let n2 = natural(&loc.tr("Export sync pack…", "导出同步包…"), true);
                            let n3 = natural(&loc.tr("Import from sync pack…", "从同步包导入…"), true);
                            let avail = ui.available_width();
                            let fits_one_row =
                                n1 + n2 + n3 + 2.0 * gap <= avail;
                            if fits_one_row {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = gap;
                                    let third = (avail - gap * 2.0) / 3.0;
                                    let user_id = team_service
                                        .as_ref()
                                        .and_then(|svc| svc.state.user.as_ref())
                                        .map(|u| u.id.clone())
                                        .unwrap_or_default();
                                    let logged_in = team_service
                                        .as_ref()
                                        .map(|svc| svc.is_logged_in())
                                        .unwrap_or(false);
                                    self.cloud_sync_action_buttons_row(
                                        ui,
                                        theme,
                                        lang,
                                        deps,
                                        &user_id,
                                        logged_in,
                                        &mut team_service,
                                        third,
                                        third,
                                        third,
                                    );
                                });
                            } else {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = gap;
                                    let half = (avail - gap) / 2.0;
                                    let user_id = team_service
                                        .as_ref()
                                        .and_then(|svc| svc.state.user.as_ref())
                                        .map(|u| u.id.clone())
                                        .unwrap_or_default();
                                    let logged_in = team_service
                                        .as_ref()
                                        .map(|svc| svc.is_logged_in())
                                        .unwrap_or(false);
                                    self.cloud_sync_action_buttons_row(
                                        ui,
                                        theme,
                                        lang,
                                        deps,
                                        &user_id,
                                        logged_in,
                                        &mut team_service,
                                        half,
                                        half,
                                        f32::MAX,
                                    );
                                });
                                // 第二行：导入按钮独占，绝不裁切。
                                ui.horizontal(|ui| {
                                    let user_id = team_service
                                        .as_ref()
                                        .and_then(|svc| svc.state.user.as_ref())
                                        .map(|u| u.id.clone())
                                        .unwrap_or_default();
                                    let logged_in = team_service
                                        .as_ref()
                                        .map(|svc| svc.is_logged_in())
                                        .unwrap_or(false);
                                    self.cloud_sync_action_import_button(
                                        ui,
                                        theme,
                                        lang,
                                        deps,
                                        logged_in,
                                        &mut team_service,
                                        n3.max(80.0),
                                    );
                                });
                            }
                        });
                    });

                if let Some(dir) = self.pending_import_dir.clone() {
                    ui.add_space(theme.spacing_panel_gap());
                    ui.group(|ui| {
                        crate::ui::icons::icon_label_row(
                            ui,
                            crate::ui::icons::IconId::Warning,
                            loc.tr("Confirm import", "导入确认"),
                            theme.font_size_body(),
                            6.0,
                            |t| t.strong().color(theme.red_color()),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "{}{}",
                                loc.tr("Pack path: ", "包路径： "),
                                dir.display()
                            ))
                            .small(),
                        );
                        if self.settings.sync_sessions && dir.join("sessions.json").exists() {
                            ui.label(loc.tr(
                                "• Will replace the current session list with sessions.json from the pack.",
                                "• 将用包内 sessions.json 替换当前会话列表。",
                            ));
                        }
                        if self.settings.sync_credentials && dir.join("credentials.json").exists() {
                            ui.label(loc.tr(
                                "• Will overwrite local encrypted credentials (same device key required).",
                                "• 将用包内凭证库覆盖本机加密文件（需同源设备密钥才解密）。",
                            ));
                        }
                        ui.horizontal(|ui| {
                            if chrome::panel_action_icon_button(
                                ui,
                                theme,
                                crate::ui::icons::IconId::Cross,
                                loc.tr("Cancel", "取消"),
                            )
                            .clicked() {
                                self.pending_import_dir = None;
                                self.message =
                                    loc.tr("Import cancelled", "已取消导入").to_string();
                            }
                            if chrome::panel_action_primary_icon_button(
                                ui,
                                theme,
                                crate::ui::icons::IconId::Check,
                                loc.tr("Confirm import", "确认导入"),
                            )
                                .clicked() {
                                let msg = self.perform_import_package(
                                    &dir,
                                    deps,
                                    lang,
                                    &mut team_service,
                                );
                                self.message = msg;
                                self.pending_import_dir = None;
                            }
                        });
                    });
                }

                if !self.message.is_empty() {
                    ui.add_space(theme.spacing_sm());
                    egui::Frame::NONE
                        .fill(theme.color_subtle_inset_fill())
                        .corner_radius(theme.radius_list_item())
                        .inner_margin(egui::Margin::symmetric(8.0 as i8, 6.0 as i8))
                        .show(ui, |ui| {
                            ui.label(
                                chrome::rich_caption(theme, &self.message)
                                    .color(theme.text_secondary()),
                            );
                        });
                }
            },
        );

        if *close_panel {
            self.pending_import_dir = None;
            self.open = false;
        }

        team_action
    }
}

/// #282：说明文字统一为要点列表，每条单独一行。
fn paint_bullet_list(
    ui: &mut egui::Ui,
    theme: &Theme,
    loc: i18n::Locale,
    items: &[(&'static str, &'static str)],
) {
    for (en, zh) in items {
        // #418：中文说明逐条过词组保护，杜绝「密 / 钥路径」类拆字。
        let zh = cjk_wrap_lines(
            ui,
            theme,
            loc.tr(*en, *zh),
            CLOUD_SYNC_ZH_PHRASES,
            ui.available_width(),
        );
        ui.label(
            chrome::rich_caption(theme, &zh).color(theme.color_form_hint()),
        );
    }
}


/// #418 / #469：云端同步面板中文说明里不可拆的词组。
/// 匹配时按字数从长到短替换，避免「加密密码」被较短的「密码」先切走。
const CLOUD_SYNC_ZH_PHRASES: &[&str] = &[
    "名称", "主机", "端口", "用户", "分组", "认证提示", "密钥路径",
    "私钥文件", "本机密钥", "本机", "登录令牌", "云端凭证", "加密密码",
    "会话密码", "备用解锁码", "解锁码", "凭证库", "同步包", "主机列表",
    "密钥派生提示", "技术细节", "整库替换", "服务器", "上传", "密文",
    "密码", "丢失", "数据", "令牌",
];

/// #469：操作审计说明 / 只读路径标签里不可拆的词组。
pub(crate) const AUDIT_ZH_PHRASES: &[&str] = &[
    "审计目录", "操作审计", "事后追查", "审计日志", "保留天数", "拦截策略", "命令片段",
];

/// #469：文件面板人话错误里不可拆的词组。
pub(crate) const SFTP_LIST_ERROR_ZH_PHRASES: &[&str] = &[
    "请换路径", "没有权限", "该目录", "目录不存在", "请检查路径",
    "无法读取", "请稍候", "子系统不可用",
];

/// #418 复验定性：egui 0.37 的折行是自家启发式（epaint text_layout
/// RowBreakCandidates——CJK 逐字都是 good candidate），U+2060 WORD JOINER
/// 是 invisible_char（无字形、不参与断行判定），对 egui 完全无效（已用
/// galley 探针实证）。因此改为**应用层预折行**：按词组+标点切 token，
/// 逐 token 量宽，超宽前在词组/标点边界插 \n，一行一个 Label 不会自折。
///
/// `phrases`：不可拆的词组（原子 token）。
pub(crate) fn cjk_wrap_lines(
    ui: &egui::Ui,
    theme: &Theme,
    text: &str,
    phrases: &[&str],
    max_width: f32,
) -> String {
    // 1) 切 token：词组优先（原子），其余逐字符（CJK）或按非 CJK 连续段。
    let mut tokens: Vec<String> = Vec::new();
    let mut rest = text.to_string();
    // 先把词组替换成占位符防止被逐字切开；长词优先，避免短词切掉长词。
    let mut placeholders: Vec<(String, String)> = Vec::new();
    let mut ranked: Vec<(usize, &str)> = phrases.iter().copied().enumerate().collect();
    ranked.sort_by(|a, b| {
        b.1.chars()
            .count()
            .cmp(&a.1.chars().count())
            .then(a.0.cmp(&b.0))
    });
    for (i, phrase) in ranked {
        if phrase.is_empty() {
            continue;
        }
        let ph = format!("\u{E000}{i}\u{E001}"); // 私有区占位，不会与正文冲突
        placeholders.push((ph.clone(), phrase.to_string()));
        rest = rest.replace(phrase, &ph);
    }
    // 逐字符切 token（标点附着在前一 token 上，词组占位符是原子）。
    let mut cur = String::new();
    let chars: Vec<char> = rest.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\u{E000}' {
            // 占位符起点：读到 E001
            let mut ph = String::new();
            ph.push(c);
            i += 1;
            while i < chars.len() && chars[i] != '\u{E001}' {
                ph.push(chars[i]);
                i += 1;
            }
            if i < chars.len() {
                ph.push('\u{E001}');
                i += 1;
            }
            if !cur.is_empty() {
                tokens.push(cur.clone());
                cur.clear();
            }
            tokens.push(ph);
        } else if is_cjk_stop(c) {
            // 句读贴到前一个 token（如「审计目录：」），避免冒号落到下一行行首。
            if !cur.is_empty() {
                cur.push(c);
                tokens.push(std::mem::take(&mut cur));
            } else if let Some(last) = tokens.last_mut() {
                last.push(c);
            } else {
                tokens.push(c.to_string());
            }
            i += 1;
        } else if is_cjk_char(c) || (c.is_ascii_punctuation() && !cur.is_empty() && !cur.chars().all(|x| x.is_ascii_alphanumeric())) {
            // CJK 字符与 ASCII 标点：标点贴前面。句读（、。；：！？）作为边界
            // 附着当前 token；非句读 ASCII 标点（如 URL 里的 / .）与前后合并。
            if !cur.is_empty() {
                tokens.push(cur.clone());
            cur.clear();
            }
            cur.push(c);
            tokens.push(cur.clone());
            cur.clear();
            i += 1;
        } else {
            // 拉丁/数字/空白：连续段为 token（空白也并入，折行时 trim 尾部）。
            cur.push(c);
            i += 1;
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    // 2) 量宽并贪心填行。
    let token_w = |t: &str| -> f32 {
        let real = placeholders
            .iter()
            .fold(t.to_string(), |acc, (ph, real)| acc.replace(ph, real));
        ui.painter()
            .layout_no_wrap(
                real.clone(),
                crate::platform::ui_font_id(theme.font_size_caption()),
                theme.text_primary(),
            )
            .size()
            .x
    };
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut line_w = 0.0f32;
    for t in tokens {
        let real = placeholders
            .iter()
            .fold(t.clone(), |acc, (ph, real)| acc.replace(ph, real));
        let w = token_w(&real);
        // sep 仅示意；token 自身宽度必须全额计入（首 token 也不例外）。
        if line_w + w <= max_width || line.is_empty() {
            line.push_str(&real);
            line_w += w;
        } else {
            lines.push(std::mem::take(&mut line));
            line.push_str(&real);
            line_w = w;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    // 3) 还原词组占位符。
    lines
        .iter()
        .map(|l| {
            placeholders
                .iter()
                .fold(l.clone(), |acc, (ph, real)| acc.replace(ph, real))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// CJK 表意文字判定（与 epaint unicode.rs 的 is_cjk_ideograph 同口径）。
fn is_cjk_char(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
        || ('\u{3400}'..='\u{4DBF}').contains(&c)
        || ('\u{2B740}'..='\u{2B81F}').contains(&c)
}

/// 中文句读：附着在前一 token 上，不单独开行。
fn is_cjk_stop(c: char) -> bool {
    matches!(c, '、' | '。' | '；' | '：' | '！' | '？' | '，')
}


#[cfg(test)]
mod cjk_wrap_tests {
    use super::{
        cjk_wrap_lines, AUDIT_ZH_PHRASES, CLOUD_SYNC_ZH_PHRASES, SFTP_LIST_ERROR_ZH_PHRASES,
    };

    fn wrap_at(text: &str, phrases: &[&str], max_width: f32) -> String {
        let ctx = egui::Context::default();
        let mut lines_out = String::new();
        let mut full = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(240.0, 2000.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    lines_out = cjk_wrap_lines(
                        ui,
                        &crate::ui::theme::Theme::dark(),
                        text,
                        phrases,
                        max_width,
                    );
                });
            },
        );
        full.textures_delta.clear();
        lines_out
    }

    fn assert_phrases_stay_whole(text: &str, phrases: &[&str], lines: &str) {
        let joined: String = lines.split('\n').collect::<Vec<_>>().concat();
        assert_eq!(joined, text, "折行不得丢字/改字；lines={lines:?}");
        for phrase in phrases {
            if !text.contains(phrase) {
                continue;
            }
            for k in 1..phrase.chars().count() {
                let prefix: String = phrase.chars().take(k).collect();
                let suffix: String = phrase.chars().skip(k).collect();
                let line_list: Vec<&str> = lines.split('\n').collect();
                for (i, line) in line_list.iter().enumerate() {
                    if line.ends_with(&prefix) {
                        let split = line_list
                            .get(i + 1)
                            .is_some_and(|next| next.starts_with(&suffix));
                        assert!(
                            !split,
                            "词组 {phrase} 被拆行：{prefix:?} 行尾 / {suffix:?} 行首\n{lines}"
                        );
                    }
                }
            }
        }
    }

    /// #418 复验定性：egui 的 U+2060 WORD JOINER 无效（invisible_char 无字形、
    /// CJK 逐字是 good break candidate）。应用层预折行必须保证：词组不跨行。
    /// 本测试用真实 egui 字体量宽，把可用宽压到必然折行的程度，断言每行
    /// 完整包含词组（词组两端不出现在行界两侧）。
    #[test]
    fn wrap_keeps_phrases_whole() {
        let text = "只同步名称、主机、端口、用户、分组、认证提示和密钥路径。密码和私钥文件留在本机。";
        let lines = wrap_at(text, CLOUD_SYNC_ZH_PHRASES, 120.0);
        println!("DBG lines={lines:?}");
        assert!(lines.contains('\n'), "窄宽下应折成多行");
        assert_phrases_stay_whole(text, CLOUD_SYNC_ZH_PHRASES, &lines);
    }

    /// #469：点查漏网词组「上传」「服务器」「审计目录」「请换路径」在窄宽下也不拆字。
    #[test]
    fn wrap_keeps_issue_469_phrases_whole() {
        let cases: &[(&str, &[&str])] = &[
            (
                "开启后，会话密码和凭证库秘密先用加密密码加封再上传，服务器只保存密文。",
                CLOUD_SYNC_ZH_PHRASES,
            ),
            (
                "技术细节：使用 Argon2id + AES-256-GCM 封存；服务器只存密文和密钥派生提示。本机密钥不能解开另一台机器的信封。",
                CLOUD_SYNC_ZH_PHRASES,
            ),
            (
                "审计目录：/workspace/foo/gui-home/.config/mistterm/audit",
                AUDIT_ZH_PHRASES,
            ),
            (
                "没有权限读取该目录，请换路径或点「上级」返回。",
                SFTP_LIST_ERROR_ZH_PHRASES,
            ),
            (
                "操作审计：把执行过什么、什么时候执行的记录下来，便于事后追查。本地审计只记录事件；已加入团队且团队开启拦截策略时，回车与命令片段会先做本地拦截、确认或放行再发送。",
                AUDIT_ZH_PHRASES,
            ),
        ];
        for (text, phrases) in cases {
            for width in [80.0, 100.0, 120.0, 160.0, 200.0] {
                let lines = wrap_at(text, phrases, width);
                assert_phrases_stay_whole(text, phrases, &lines);
            }
        }
        // 句读贴在词组后：不得出现「审计目录」与全角冒号分处两行。
        let dir_lines = wrap_at(
            "审计目录：/workspace/foo/gui-home/.config/mistterm/audit",
            AUDIT_ZH_PHRASES,
            80.0,
        );
        assert!(
            !dir_lines.split('\n').any(|line| line.starts_with('：')),
            "全角冒号不应落到下一行行首：{dir_lines:?}"
        );
        assert!(
            dir_lines.contains("审计目录：") || dir_lines.lines().any(|l| l.ends_with("审计目录：")),
            "审计目录应与全角冒号同处：{dir_lines:?}"
        );
    }
}
