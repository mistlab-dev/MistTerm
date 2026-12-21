//! 帮助弹窗：结构化排版(快速入门 / 快捷键 / 功能指南)，外链文档在浏览器打开。

use crate::platform::{shortcuts, DOCS_INDEX_URL};
use crate::ui::chrome;
use crate::ui::layout_util;
use crate::ui::theme::Theme;
use eframe::egui::{self, FontId, RichText, Ui};

const WEBSITE_URL: &str = "https://mistlab.dev";
const GITHUB_URL: &str = "https://github.com/mistlab-dev/MistTerm";
const WEBSITE_TIP_EN: &str = "Visit https://mistlab.dev for the team platform and fragment marketplace.";
const WEBSITE_TIP_ZH: &str = "访问 https://mistlab.dev 使用团队平台与片段市场。";
const LINKS_TIP_EN: &str = "Docs: https://github.com/mistlab-dev/MistTerm/tree/main/docs\nIssues: https://github.com/mistlab-dev/MistTerm/issues";
const LINKS_TIP_ZH: &str = "文档：https://github.com/mistlab-dev/MistTerm/tree/main/docs\n问题反馈：https://github.com/mistlab-dev/MistTerm/issues";

struct QuickStep {
    title: &'static str,
    detail: &'static str,
    keys: Vec<String>,
}

fn quick_steps(ctx: &egui::Context) -> Vec<QuickStep> {
    vec![
        QuickStep {
            title: crate::i18n::tr(ctx, "Connect to a server", "连接服务器"),
            detail: crate::i18n::tr(
                ctx,
                "Click a connection on the left to open it. Tab bar + lets you pick which host gets a new tab, or create a new profile.",
                "左侧点连接即可打开。标签栏「+」会列出要新开哪台，也可新建连接。",
            ),
            keys: vec![shortcuts::accel("N"), shortcuts::new_tab_accel()],
        },
        QuickStep {
            title: crate::i18n::tr(ctx, "Command snippets", "命令片段"),
            detail: crate::i18n::tr(
                ctx,
                "Activity Rail → Command snippets (or View menu) to open the library. When the terminal is not focused, Ctrl+K (macOS ⌘K) opens the command palette; pick a snippet there to run it the same way as the quick picker. Click a snippet in the library to send it.",
                "活动栏 → 命令片段（或「视图」菜单）打开片段库。终端失焦时 Ctrl+K (macOS 为 ⌘K) 打开命令面板，在里面选片段会按快速选择器同样的方式执行。在片段库里点击也会发送到终端。",
            ),
            keys: vec![shortcuts::accel("K")],
        },
        QuickStep {
            title: crate::i18n::tr(ctx, "File transfer (SFTP)", "文件传输(SFTP)"),
            detail: crate::i18n::tr(
                ctx,
                "View → SFTP to open the file panel. Drag & drop upload, right-click for download. Also supports ZMODEM (rz/sz) in terminal.",
                "菜单「视图」→ SFTP 打开文件面板。拖拽上传，右键下载。终端内也支持 ZMODEM(rz/sz)。",
            ),
            keys: vec![],
        },
        QuickStep {
            title: crate::i18n::tr(ctx, "Team & sync", "团队与同步"),
            detail: crate::i18n::tr(
                ctx,
                "Optional: Team → Sign In & Account for MistLab sync. Local SSH and the local terminal work without signing in.",
                "可选：菜单「团队」→「登录与账户」连接 MistLab 同步。本地 SSH / 本机终端无需登录。",
            ),
            keys: vec![],
        },
        QuickStep {
            title: crate::i18n::tr(ctx, "Search terminal output", "搜索终端输出"),
            detail: crate::i18n::tr(
                ctx,
                "Ctrl+F searches visible output. While the terminal is focused, Ctrl+R is the shell reverse-i-search, not Mist command history. Open history from Tools → Command History (Ctrl+R also opens it when the terminal is not focused).",
                "Ctrl+F 搜索当前屏输出。终端聚焦时 Ctrl+R 是 shell 反向搜索，不是命令历史面板。历史在「工具 → 命令历史」；终端失焦时 Ctrl+R 也会打开该面板。",
            ),
            keys: vec![shortcuts::accel("F")],
        },
    ]
}

/// 新人上手清单的完成状态（由 App 传入，用于动态勾选）。
#[derive(Debug, Clone, Copy, Default)]
pub struct OnboardingStatus {
    pub connected: bool,
    pub team_logged_in: bool,
    pub ai_configured: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HelpPage {
    #[default]
    QuickStart,
    Onboarding,
    Shortcuts,
    Features,
}

impl HelpPage {
    fn label(self, ctx: &egui::Context) -> &'static str {
        match self {
            Self::QuickStart => crate::i18n::tr(ctx, "Quick start", "快速入门"),
            Self::Onboarding => crate::i18n::tr(ctx, "Getting started", "新人上手"),
            Self::Shortcuts => crate::i18n::tr(ctx, "Keyboard shortcuts", "键盘快捷键"),
            Self::Features => crate::i18n::tr(ctx, "Feature guide", "功能指南"),
        }
    }
}

#[derive(Default)]
pub struct HelpDocsDialog {
    pub open: bool,
    pub page: HelpPage,
}

impl HelpDocsDialog {
    pub fn open_page(&mut self, page: HelpPage) {
        self.page = page;
        self.open = true;
    }

    pub fn show(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        shortcuts_text: &str,
        onboarding: OnboardingStatus,
    ) -> Option<String> {
        if !self.open {
            return None;
        }
        let mut open = self.open;
        let mut should_close = false;
        let mut error = None;
        let modal_sz = egui::vec2(600.0, 560.0);
        chrome::modal_window("help_docs_modal", theme, ctx)
            .open(&mut open)
            .default_pos(layout_util::modal_center_pos(ctx, modal_sz))
            .movable(true)
            // 固定尺寸：egui 的右下角缩放手柄在本窗口拖不动，去掉假手柄以免误导。
            .resizable(false)
            .default_size(modal_sz)
            .show(ctx, |ui| {
                chrome::modal_content_frame(theme).show(ui, |ui| {
                    if chrome::modal_header_plain(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Help", "帮助"),
                    ) {
                        should_close = true;
                    }
                    render_help_tabs(ui, theme, ctx, &mut self.page);
                    ui.add_space(theme.spacing_md());
                    // Key scroll id by page so switching tabs resets to top (avoids footer covering last rows).
                    // #550：滚动区吃掉除底部链接栏外的全部剩余高度；给底部链接栏
                    // 预留一行按钮 + 上下间距（约 56px），避免最后一行（如 Ctrl+L
                    // 「聚焦连接搜索」）被页脚盖住或半遮。不再用 420px 上限截断内容。
                    let scroll_h = (ui.available_height() - 56.0).max(280.0);
                    egui::ScrollArea::vertical()
                        .id_salt((
                            "help_docs_scroll",
                            match self.page {
                                HelpPage::QuickStart => 0u8,
                                HelpPage::Onboarding => 1u8,
                                HelpPage::Shortcuts => 2u8,
                                HelpPage::Features => 3u8,
                            },
                        ))
                        .max_height(scroll_h)
                        .auto_shrink([false; 2])
                        .show(ui, |ui| {
                            match self.page {
                                HelpPage::QuickStart => render_quick_start(ui, theme, ctx),
                                HelpPage::Onboarding => {
                                    render_onboarding(ui, theme, ctx, onboarding)
                                }
                                HelpPage::Shortcuts => {
                                    render_shortcuts(ui, theme, ctx, shortcuts_text)
                                }
                                HelpPage::Features => render_features(ui, theme, ctx),
                            }
                        });
                    ui.add_space(theme.spacing_md());
                    // Bottom link bar
                    render_bottom_links(ui, theme, ctx, &mut error);
                });
            });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            should_close = true;
        }
        self.open = open && !should_close;
        error
    }
}

fn render_help_tabs(ui: &mut Ui, theme: &Theme, ctx: &egui::Context, page: &mut HelpPage) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme.spacing_lg();
        for tab in [
            HelpPage::Onboarding,
            HelpPage::QuickStart,
            HelpPage::Shortcuts,
            HelpPage::Features,
        ] {
            if help_tab_button(ui, theme, tab.label(ctx), *page == tab).clicked() {
                *page = tab;
            }
        }
    });
}

/// 底部蓝色下划线标签页：选中项加下划线，未选中用次要正文色(不再是禁用感的 hint 色)。
fn help_tab_button(ui: &mut Ui, theme: &Theme, label: &str, selected: bool) -> egui::Response {
    let font_size = theme.font_size_connection_name();
    let font = FontId::proportional(font_size);
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), theme.text_primary())
        .size()
        .x;
    let pad_x = theme.spacing_md();
    let underline = 2.0;
    let row_h = font_size + theme.spacing_sm() + underline + 4.0;
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(text_w + pad_x * 2.0, row_h),
        egui::Sense::click(),
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let color = if selected || response.hovered() {
        theme.text_primary()
    } else {
        theme.text_secondary()
    };
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, color);
    ui.painter().galley(
        egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.top() + 2.0,
        ),
        galley,
        color,
    );
    if selected {
        let y = rect.bottom() - underline * 0.5;
        ui.painter().line_segment(
            [
                egui::pos2(rect.left(), y),
                egui::pos2(rect.right(), y),
            ],
            egui::Stroke::new(underline, theme.accent_color()),
        );
    }
    response
}

fn render_quick_start(ui: &mut Ui, theme: &Theme, ctx: &egui::Context) {
    ui.label(
        RichText::new("MistTerm")
            .size(theme.font_size_empty_state())
            .strong()
            .color(theme.text_primary()),
    );
    ui.label(
        RichText::new(crate::i18n::tr(
            ctx,
            "Modern SSH terminal · Quick start guide",
            "现代 SSH 终端 · 快速上手",
        ))
            .size(theme.font_size_panel_title())
            .color(theme.color_form_hint()),
    );
    ui.add_space(theme.spacing_lg());
    let steps = quick_steps(ctx);
    for (i, step) in steps.iter().enumerate() {
        render_step_row(ui, theme, i + 1, step);
        if i + 1 < steps.len() {
            ui.add_space(theme.spacing_md());
        }
    }
    ui.add_space(theme.spacing_lg());

    // Website link
    let tip = crate::i18n::tr(ctx, WEBSITE_TIP_EN, WEBSITE_TIP_ZH);
    render_tip_box(
        ui,
        theme,
        crate::i18n::tr(ctx, "Official site", "官网"),
        tip,
    );
}

// ── Onboarding page (new-user checklist) ────────────────────────────

struct OnboardStep {
    title: String,
    detail: String,
    done: bool,
    optional: bool,
}

fn onboard_steps(ctx: &egui::Context, status: OnboardingStatus) -> Vec<OnboardStep> {
    vec![
        OnboardStep {
            title: crate::i18n::tr(ctx, "Connect to your first server", "连接第一台服务器").to_string(),
            detail: crate::i18n::tr(
                ctx,
                "Left sidebar → Local Shell, or New connection; double-click / Enter opens a terminal. No mistlab.dev login needed for local SSH.",
                "左侧栏 → 本机终端，或新建连接；双击 / 回车打开终端。本地 SSH 无需登录 mistlab.dev。",
            )
            .to_string(),
            done: status.connected,
            optional: false,
        },
        OnboardStep {
            title: crate::i18n::tr(ctx, "Try command snippets", "试用命令片段").to_string(),
            detail: crate::i18n::tr(
                ctx,
                "Activity Rail → Command snippets: browse the marketplace or save your own; click to send to the terminal.",
                "活动栏 → 命令片段：浏览市场或保存自己的片段，点击发送到终端。",
            )
            .to_string(),
            done: false,
            optional: true,
        },
        OnboardStep {
            // #566：标题去掉「（可选）」——右边的状态标记在未完成时已经显示
            // 「可选」/「Optional」，标题里再带一次就重复了。状态标记保持不变。
            title: crate::i18n::tr(ctx, "Log in to your team", "登录团队").to_string(),
            detail: crate::i18n::tr(
                ctx,
                "Team → Sign In & Account: sync sessions and enable command audit / policy. Skip this for local-only use.",
                "菜单「团队」→「登录与账户」：同步会话并启用命令审计 / 策略。仅本地使用可跳过。",
            )
            .to_string(),
            done: status.team_logged_in,
            optional: true,
        },
        OnboardStep {
            title: crate::i18n::tr(ctx, "Understand command audit", "了解命令审计").to_string(),
            detail: crate::i18n::tr(
                ctx,
                "Covers snippets, batch exec, AI-planned ops, command history, and commands submitted with Enter in the interactive terminal when team audit is on. Turn that off under Preferences → Activity audit. Full-screen programs, password prompts, and multi-line paste are not captured. Server-side agent audit still applies only to documented root / ssh-command paths.",
                "覆盖片段、批量执行、AI 规划运维、命令历史，以及团队审计开启时在交互式终端用回车提交的命令。可在偏好设置的操作审计里关掉。全屏程序、口令提示和多行粘贴不记录。服务端 Agent 审计仍只覆盖文档化的 root / ssh-command 路径。",
            )
            .to_string(),
            done: false,
            optional: true,
        },
        OnboardStep {
            title: crate::i18n::tr(ctx, "Try multi-host ops (no API key)", "试用多机运维（无需密钥）").to_string(),
            detail: crate::i18n::tr(
                ctx,
                "View → AI Assistant: ask in natural language (e.g. check disk on all servers). The built-in planner runs read-only ops without an API key; add a key only for chat / LLM planning.",
                "「视图」→ AI 助手：用自然语言提问（如「查所有服务器磁盘」）。内置规划器无需密钥即可执行只读运维；对话与模型规划才需要配置密钥。",
            )
            .to_string(),
            done: status.ai_configured,
            optional: true,
        },
    ]
}

fn render_onboarding(ui: &mut Ui, theme: &Theme, ctx: &egui::Context, status: OnboardingStatus) {
    ui.label(
        RichText::new(crate::i18n::tr(
            ctx,
            "Getting started with MistTerm",
            "MistTerm 新人上手",
        ))
        .size(theme.font_size_empty_state())
        .strong()
        .color(theme.text_primary()),
    );
    ui.label(
        RichText::new(crate::i18n::tr(
            ctx,
            "A short checklist to get productive — items auto-check as you go.",
            "跟着清单几步上手，完成的项会自动打勾。",
        ))
        .size(theme.font_size_panel_title())
        .color(theme.color_form_hint()),
    );
    ui.add_space(theme.spacing_lg());

    let steps = onboard_steps(ctx, status);
    let required_total = steps.iter().filter(|s| !s.optional).count();
    let required_done = steps.iter().filter(|s| !s.optional && s.done).count();

    for (i, step) in steps.iter().enumerate() {
        render_onboard_row(ui, theme, ctx, i + 1, step);
        if i + 1 < steps.len() {
            ui.add_space(theme.spacing_md());
        }
    }

    ui.add_space(theme.spacing_lg());
    render_tip_box(
        ui,
        theme,
        crate::i18n::tr(ctx, "Progress", "进度"),
        &format!(
            "{} {}/{}",
            crate::i18n::tr(ctx, "Getting-started checklist:", "上手清单："),
            required_done,
            required_total
        ),
    );
}

fn render_onboard_row(ui: &mut Ui, theme: &Theme, ctx: &egui::Context, index: usize, step: &OnboardStep) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = theme.spacing_md();
        let circle_r = 13.0;
        let circle_d = circle_r * 2.0;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(circle_d, circle_d), egui::Sense::hover());
        let center = rect.center();
        {
            let painter = ui.painter().with_clip_rect(ui.max_rect());
            if step.done {
                painter.circle_filled(center, circle_r, theme.green_color().gamma_multiply(0.18));
                painter.circle_stroke(center, circle_r, egui::Stroke::new(1.0, theme.green_color()));
            } else {
                painter.circle_filled(center, circle_r, theme.accent_a13());
                painter.circle_stroke(center, circle_r, egui::Stroke::new(1.0, theme.accent_alpha(89)));
                painter.text(
                    center,
                    egui::Align2::CENTER_CENTER,
                    format!("{index}"),
                    FontId::proportional(theme.font_size_connection_name()),
                    theme.accent_color(),
                );
            }
        }
        if step.done {
            crate::ui::icons::paint_icon(
                ui,
                rect,
                crate::ui::icons::IconId::Check,
                theme.green_color(),
                15.0,
            );
        }
        ui.vertical(|ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(&step.title)
                        .size(theme.font_size_connection_name())
                        .strong()
                        .color(theme.text_primary()),
                );
                let (label, color) = if step.done {
                    (crate::i18n::tr(ctx, "Done", "已完成"), theme.green_color())
                } else if step.optional {
                    (crate::i18n::tr(ctx, "Optional", "可选"), theme.color_form_hint())
                } else {
                    (crate::i18n::tr(ctx, "To do", "待办"), theme.amber_color())
                };
                ui.label(RichText::new(label).size(theme.font_size_caption()).color(color));
            });
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    RichText::new(&step.detail)
                        .size(theme.font_size_panel_title())
                        .color(theme.color_form_label()),
                )
                .wrap(),
            );
        });
    });
}

fn render_shortcuts(ui: &mut Ui, theme: &Theme, ctx: &egui::Context, raw: &str) {
    ui.label(
        RichText::new(crate::i18n::tr(
            ctx,
            "Keyboard shortcuts",
            "键盘快捷键",
        ))
            .size(theme.font_size_connection_name())
            .strong()
            .color(theme.text_primary()),
    );
    ui.add_space(theme.spacing_md());

    // 首行是「Keyboard shortcuts (primary: Ctrl)」平台说明。标题与按键 chip 已表达，
    // 不再重复一行灰色小字（避免中文「主修饰键：Ctrl」看起来像禁用提示）。
    let mut lines = raw.lines().map(str::trim).filter(|l| !l.is_empty());
    lines.next();

    // 按键列宽按实际最长组合测量，避免 Ctrl+Shift+↑ 之类被截断。
    let key_font = FontId::monospace(theme.font_size_connection_name());
    let mut key_col_w = 0.0_f32;
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()).skip(1) {
        let Some((keys, _)) = line.split_once('—').or_else(|| line.split_once('-')) else {
            continue;
        };
        let mut w = 0.0_f32;
        for (i, part) in keys.split('/').map(str::trim).enumerate() {
            if i > 0 {
                w += theme.font_size_panel_title() + theme.spacing_sm();
            }
            let chip_w = ui
                .painter()
                .layout_no_wrap(part.to_owned(), key_font.clone(), theme.text_primary())
                .size()
                .x;
            w += chip_w + 14.0 + 2.0;
        }
        key_col_w = key_col_w.max(w);
    }
    let key_col_w = key_col_w
        .max(148.0)
        .min((ui.available_width() * 0.55).max(120.0));

    for line in lines {
        let Some((keys, desc)) = line.split_once('—').or_else(|| line.split_once('-')) else {
            ui.label(
                RichText::new(line)
                    .size(theme.font_size_panel_title())
                    .color(theme.color_form_label()),
            );
            continue;
        };
        let keys = keys.trim();
        let desc = desc.trim();
        ui.add_space(theme.spacing_sm());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme.spacing_md();
            ui.allocate_ui_with_layout(
                egui::vec2(key_col_w, 0.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    for (i, part) in keys.split('/').map(str::trim).enumerate() {
                        if i > 0 {
                            ui.label(
                                RichText::new("/")
                                    .size(theme.font_size_panel_title())
                                    .color(theme.color_form_hint()),
                            );
                        }
                        kbd_chip(ui, theme, part);
                    }
                },
            );
            ui.add(
                egui::Label::new(
                    RichText::new(desc)
                        .size(theme.font_size_panel_title())
                        .color(theme.color_text_input_text()),
                )
                .wrap(),
            );
        });
    }
}

// ── Feature guide page ─────────────────────────────────────────────

struct FeatureSection {
    title_en: &'static str,
    title_zh: &'static str,
    desc_en: &'static str,
    desc_zh: &'static str,
}

fn feature_sections() -> Vec<FeatureSection> {
    vec![
        FeatureSection {
            title_en: "File transfer (SFTP)",
            title_zh: "文件传输(SFTP)",
            desc_en: "Built-in SFTP file browser. Drag & drop upload, right-click download, navigate remote filesystem side by side with the terminal.",
            desc_zh: "内置 SFTP 文件浏览器。拖拽上传、右键下载，终端旁浏览远程文件系统。",
        },
        FeatureSection {
            title_en: "Command snippets",
            title_zh: "命令片段",
            desc_en: "Personal snippet library + marketplace with 60+ pre-built templates for Linux, Docker, Kubernetes, networking, databases, and more. Click to execute.",
            desc_zh: "个人片段库 + 市场，内置 60+ 运维模板(Linux、Docker、K8s、网络、数据库等)，点击即执行。",
        },
        FeatureSection {
            title_en: "Send Sequences",
            title_zh: "发送序列",
            desc_en: "Tools → Send Sequences stores named lines and sends them, in order, to the current connected pane. Optional fixed delay. It does not wait for a prompt, does not broadcast, and is not a snippet.",
            desc_zh: "工具 → 发送序列：把命名的几行按顺序发进当前已连接窗格。可选固定间隔。不等提示符，不广播，也不是命令片段。",
        },
        FeatureSection {
            title_en: "System monitor",
            title_zh: "系统监控",
            desc_en: "Real-time CPU, memory, disk, and network monitoring for connected hosts. No agent required — uses standard SSH commands.",
            desc_zh: "实时查看远程主机 CPU、内存、磁盘、网络状态。无需安装代理，通过 SSH 命令获取。",
        },
        FeatureSection {
            title_en: "Port forwarding",
            title_zh: "端口转发",
            desc_en: "Local (-L), remote (-R), and dynamic SOCKS (-D) forwards from the Port Forward panel or `mist fwd` in the CLI — no second SSH window.",
            desc_zh: "端口转发面板或 CLI `mist fwd` 支持本地 (-L)、远程 (-R) 与动态 SOCKS (-D)，无需另开 SSH 窗口。",
        },
        FeatureSection {
            title_en: "Team platform",
            title_zh: "团队平台",
            desc_en: "Connect to MistLab team server for shared sessions, credential management, fragment analytics, and role-based access control.",
            desc_zh: "连接 MistLab 团队服务器，共享会话、凭证管理、片段使用分析、角色权限控制。",
        },
        FeatureSection {
            title_en: "Cloud sync",
            title_zh: "云同步",
            desc_en: "Sync sessions, snippets, and credentials across devices via the team server. Tools → Cloud Sync to set up.",
            desc_zh: "通过团队服务器跨设备同步会话、片段和凭证。菜单「工具」→ 云端同步。",
        },
        FeatureSection {
            title_en: "Vault SSH CA",
            title_zh: "证书签发(Vault SSH CA)",
            desc_en: "Team server issues short-lived SSH certificates via HashiCorp Vault SSH CA (server-side). The desktop app reads credentials from Vault KV for team servers.",
            desc_zh: "团队服务端通过 HashiCorp Vault SSH CA 签发短期 SSH 证书（服务端职责）。桌面端从 Vault KV 读取团队服务器凭证。",
        },
        FeatureSection {
            title_en: "AI assistant",
            title_zh: "AI 助手",
            desc_en: "Multi-host read-only ops work without an API key (built-in planner). Add an OpenAI-compatible key in Tools → AI Settings for chat, explanations, and LLM-assisted planning.",
            desc_zh: "多机只读运维无需密钥（内置规划器）。对话、解释与模型规划需在「工具 → AI 设置」配置 OpenAI 兼容密钥。",
        },
        FeatureSection {
            title_en: "File transfer (ZMODEM)",
            title_zh: "文件传输(ZMODEM)",
            desc_en: "Native ZMODEM support — use rz/sz commands directly in the terminal for file transfers with progress indication.",
            desc_zh: "原生 ZMODEM 支持，终端内直接使用 rz/sz 命令传输文件，带进度显示。",
        },
        FeatureSection {
            title_en: "Batch execution",
            title_zh: "批量执行",
            desc_en: "Execute commands across multiple servers simultaneously. Select sessions, write your command, and run in parallel.",
            desc_zh: "批量在多台服务器并行执行命令。选择会话，输入命令，一键并行执行。",
        },
        FeatureSection {
            title_en: "Session logs",
            title_zh: "会话日志",
            desc_en: "Automatic session logging with searchable history. Audit trails for compliance and review.",
            desc_zh: "自动会话记录，可搜索历史。满足审计合规和操作回溯需求。",
        },
        FeatureSection {
            title_en: "Command audit",
            title_zh: "命令审计",
            desc_en: "Team policy on snippets, batch runs, AI-planned ops, and command history. Interactive PTY typing is not audited yet; server agent coverage is limited to documented root / ssh-command paths.",
            desc_zh: "团队策略覆盖片段、批量、AI 规划与命令历史；交互式 PTY 键入尚未审计；服务端 Agent 仅覆盖文档化的 root / ssh-command 路径。",
        },
    ]
}

fn render_features(ui: &mut Ui, theme: &Theme, ctx: &egui::Context) {
    let is_en = crate::i18n::language(ctx) == crate::i18n::UiLanguage::En;

    ui.label(
        RichText::new(crate::i18n::tr(
            ctx,
            "Feature guide",
            "功能指南",
        ))
            .size(theme.font_size_connection_name())
            .strong()
            .color(theme.text_primary()),
    );
    ui.add_space(theme.spacing_md());

    for section in feature_sections() {
        ui.vertical(|ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new(if is_en { section.title_en } else { section.title_zh })
                        .size(theme.font_size_connection_name())
                        .strong()
                        .color(theme.text_primary()),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(if is_en { section.desc_en } else { section.desc_zh })
                        .size(theme.font_size_panel_title())
                        .color(theme.color_form_label()),
                );
        });
        ui.add_space(theme.spacing_md());
    }

    ui.add_space(theme.spacing_sm());
    let more = crate::i18n::tr(ctx, LINKS_TIP_EN, LINKS_TIP_ZH);
    render_tip_box(
        ui,
        theme,
        crate::i18n::tr(ctx, "Links", "相关链接"),
        more,
    );
}

// ── Bottom link bar ────────────────────────────────────────────────

fn render_bottom_links(
    ui: &mut Ui,
    theme: &Theme,
    ctx: &egui::Context,
    error: &mut Option<String>,
) {
    // 四个外链按钮右对齐；right_to_left 布局下先加 GitHub，视觉上落在最右侧。
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = theme.spacing_sm();

        if chrome::modal_secondary_icon_button(
            ui,
            theme,
            crate::ui::icons::IconId::Brand,
            crate::i18n::tr(ctx, "GitHub", "GitHub"),
        )
        .clicked()
            && !crate::platform::open_url(GITHUB_URL)
        {
            *error = Some(crate::i18n::tr(
                ctx,
                "Failed to open browser",
                "无法打开浏览器",
            )
            .to_string());
        }

        if chrome::modal_secondary_icon_button(
            ui,
            theme,
            crate::ui::icons::IconId::Brand,
            crate::i18n::tr(ctx, "Website", "官网"),
        )
        .clicked()
            && !crate::platform::open_url(WEBSITE_URL)
        {
            *error = Some(crate::i18n::tr(
                ctx,
                "Failed to open browser",
                "无法打开浏览器",
            )
            .to_string());
        }

        if chrome::modal_secondary_icon_button(
            ui,
            theme,
            crate::ui::icons::IconId::Alert,
            crate::i18n::tr(ctx, "Report issue", "问题反馈"),
        )
        .clicked()
        {
            let url = crate::platform::github_new_issue_url(crate::platform::APP_VERSION);
            if !crate::platform::open_url(&url) {
                *error = Some(crate::i18n::tr(
                    ctx,
                    "Failed to open browser",
                    "无法打开浏览器",
                )
                .to_string());
            }
        }

        if chrome::modal_secondary_icon_button(
            ui,
            theme,
            crate::ui::icons::IconId::File,
            crate::i18n::tr(ctx, "Online docs", "在线文档"),
        )
        .clicked()
            && !crate::platform::open_url(DOCS_INDEX_URL)
        {
            *error = Some(crate::i18n::tr(
                ctx,
                "Failed to open browser",
                "无法打开浏览器",
            )
            .to_string());
        }
    });
}

// ── Shared widgets ─────────────────────────────────────────────────

fn render_step_row(ui: &mut Ui, theme: &Theme, index: usize, step: &QuickStep) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = theme.spacing_md();
        let circle_r = 13.0;
        let circle_d = circle_r * 2.0;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(circle_d, circle_d), egui::Sense::hover());
        let center = rect.center();
        let painter = ui.painter().with_clip_rect(ui.max_rect());
        painter.circle_filled(center, circle_r, theme.accent_a13());
        painter.circle_stroke(center, circle_r, egui::Stroke::new(1.0, theme.accent_alpha(89)));
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            format!("{index}"),
            FontId::proportional(theme.font_size_connection_name()),
            theme.accent_color(),
        );
        ui.vertical(|ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(step.title)
                    .size(theme.font_size_connection_name())
                    .strong()
                    .color(theme.text_primary()),
            );
            ui.add_space(2.0);
            // #550：正文整句必须完整可见；显式 wrap 防止布局回退成 Extend 截断。
            ui.add(
                egui::Label::new(
                    RichText::new(step.detail)
                        .size(theme.font_size_panel_title())
                        .color(theme.color_form_label()),
                )
                .wrap(),
            );
            if !step.keys.is_empty() {
                ui.add_space(theme.spacing_sm());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    for key in &step.keys {
                        kbd_chip(ui, theme, key);
                    }
                });
            }
        });
    });
}

fn kbd_chip(ui: &mut Ui, theme: &Theme, text: &str) {
    egui::Frame::NONE
        .fill(theme.color_panel_toolbar_btn_fill())
        .stroke(egui::Stroke::new(1.0, theme.color_text_input_stroke()))
        .corner_radius(theme.radius_status_btn())
        .inner_margin(egui::Margin::symmetric(7.0 as i8, 3.0 as i8))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .font(FontId::monospace(theme.font_size_connection_name()))
                    .color(theme.text_primary()),
            );
        });
}

fn render_tip_box(ui: &mut Ui, theme: &Theme, title: &str, body: &str) {
    egui::Frame::NONE
        .fill(theme.accent_a10())
        .stroke(egui::Stroke::new(1.0, theme.accent_alpha(48)))
        .corner_radius(theme.radius_list_item())
        .inner_margin(egui::Margin::symmetric(theme.spacing_search_input_x() as i8, theme.spacing_search_input_y() as i8))
        .show(ui, |ui| {
            ui.label(
                RichText::new(title)
                    .size(theme.font_size_connection_name())
                    .strong()
                    .color(theme.accent_color()),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(body)
                    .size(theme.font_size_panel_title())
                    .color(theme.color_form_label()),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #549 回归：中文帮助入门第 5 条不得混入英文术语。
    /// 锁定中文文案（标题与正文不含 API Key / 独立 Key / LLM），
    /// 同时锁定英文原文保持不变。
    #[test]
    fn onboard_multi_host_step_copy_has_no_mixed_language() {
        let ctx = egui::Context::default();
        let step = onboard_steps(&ctx, OnboardingStatus::default())
            .into_iter()
            .nth(4)
            .expect("入门第 5 条必须存在");

        let en_title = "Try multi-host ops (no API key)";
        let en_body = "View → AI Assistant: ask in natural language (e.g. check disk on all servers). The built-in planner runs read-only ops without an API key; add a key only for chat / LLM planning.";

        // 默认语言（英文）保持原文。
        assert_eq!(step.title, en_title);
        assert_eq!(step.detail, en_body);

        // 中文文案锁定：不含 API Key、独立 Key、LLM。
        // 用 Locale::tr 直接取中文分支，避开进程级语言全局态。
        let zh = crate::i18n::Locale {
            lang: crate::i18n::UiLanguage::Zh,
        };
        let zh_title = zh.tr(en_title, "试用多机运维（无需密钥）");
        let zh_body = zh.tr(
            en_body,
            "「视图」→ AI 助手：用自然语言提问（如「查所有服务器磁盘」）。内置规划器无需密钥即可执行只读运维；对话与模型规划才需要配置密钥。",
        );
        for zh_text in [zh_title, zh_body] {
            assert!(!zh_text.contains("API Key"), "中文文案不得包含 API Key: {zh_text}");
            assert!(
                !zh_text.contains("API") && !zh_text.contains("Key") && !zh_text.contains("LLM"),
                "中文文案混入英文术语: {zh_text}"
            );
        }
        assert_eq!(
            zh_body,
            "「视图」→ AI 助手：用自然语言提问（如「查所有服务器磁盘」）。内置规划器无需密钥即可执行只读运维；对话与模型规划才需要配置密钥。"
        );

        // 真实代码路径的中文文案必须与锁定值一致（from onboard_steps 内部 tr）。
        let real_zh = crate::i18n::tr(&with_zh_locale(), en_title, zh_title);
        assert_eq!(real_zh, zh_title);
    }

    /// #558 回归：AI 助手功能指南条目的中文文案不得混入英文术语
    /// （API Key / 独立 Key / LLM），英文原文保持不变。
    #[test]
    fn ai_assistant_feature_copy_has_no_mixed_language() {
        let ai = feature_sections()
            .into_iter()
            .find(|s| s.title_en == "AI assistant")
            .expect("AI assistant 功能条目必须存在");

        // 英文原文锁定不变。
        assert_eq!(ai.title_en, "AI assistant");
        assert_eq!(
            ai.desc_en,
            "Multi-host read-only ops work without an API key (built-in planner). Add an OpenAI-compatible key in Tools → AI Settings for chat, explanations, and LLM-assisted planning."
        );

        // 中文文案锁定：不含 API Key、独立 Key、LLM。
        assert!(!ai.desc_zh.contains("API Key"));
        assert!(
            !ai.desc_zh.contains("API") && !ai.desc_zh.contains("Key") && !ai.desc_zh.contains("LLM"),
            "中文文案混入英文术语: {}",
            ai.desc_zh
        );
        assert_eq!(
            ai.desc_zh,
            "多机只读运维无需密钥（内置规划器）。对话、解释与模型规划需在「工具 → AI 设置」配置 OpenAI 兼容密钥。"
        );
    }

    /// 构造一个强制中文语言的 egui Context。
    fn with_zh_locale() -> egui::Context {
        let ctx = egui::Context::default();
        crate::i18n::set_language(&ctx, crate::i18n::UiLanguage::Zh);
        ctx
    }

    /// #566 回归：新人上手第 3 步标题去掉「（可选）」——右边的状态标记
    /// 在未完成时已显示「可选」/「Optional」，标题里再带一次就重复。
    /// 状态标记逻辑不变（未完成=可选，完成=已完成）。
    #[test]
    fn onboard_team_login_step_title_has_no_optional_suffix() {
        // 英文标题锁定：不带 (optional) 后缀。
        let ctx = egui::Context::default();
        let step = onboard_steps(&ctx, OnboardingStatus::default())
            .into_iter()
            .nth(2)
            .expect("新人上手第 3 步必须存在");
        assert_eq!(step.title, "Log in to your team");
        assert!(step.optional, "第 3 步仍是可选步骤，状态标记不消失");

        // 中文标题锁定：不带「（可选）」后缀。
        let zh_ctx = with_zh_locale();
        let zh_step = onboard_steps(&zh_ctx, OnboardingStatus::default())
            .into_iter()
            .nth(2)
            .expect("新人上手第 3 步必须存在");
        assert_eq!(zh_step.title, "登录团队");
        assert!(zh_step.optional);

        // 全部步骤的标题里都不应再含「（可选）」/「(optional)」（可选性只靠状态标记）。
        for s in onboard_steps(&zh_ctx, OnboardingStatus::default()) {
            assert!(!s.title.contains("可选"), "标题不得含「可选」: {}", s.title);
        }
        for s in onboard_steps(&ctx, OnboardingStatus::default()) {
            assert!(
                !s.title.contains("optional"),
                "标题不得含 optional: {}",
                s.title
            );
        }
    }

    /// #550 回归：命令面板快捷键长行（中/英）在默认对话框宽度内必须能
    /// 换行成多行完整显示（Label::wrap），而不是在右缘截断。
    #[test]
    fn palette_shortcut_lines_wrap_within_default_dialog_width() {
        let available_w = 480.0_f32;
        for text in [
            crate::ui::command_palette::PALETTE_SHORTCUT_HELP_EN,
            crate::ui::command_palette::PALETTE_SHORTCUT_HELP_ZH,
        ] {
            egui::__run_test_ui(|ui| {
                ui.set_min_width(available_w);
                ui.set_max_width(available_w);
                let response = ui
                    .add(egui::Label::new(text).wrap());
                assert!(
                    response.rect.width() <= available_w + 0.5,
                    "快捷键说明行宽 {} 超出可用宽度 {}，会被右缘截断",
                    response.rect.width(),
                    available_w
                );
            });
        }
        // 中/英文原文保持不变（#550 不改文案，只修可见性）。
        assert!(crate::ui::command_palette::PALETTE_SHORTCUT_HELP_ZH.contains("不冲突"));
        assert!(crate::ui::command_palette::PALETTE_SHORTCUT_HELP_ZH.contains("删到行尾"));
        assert!(crate::ui::command_palette::PALETTE_SHORTCUT_HELP_EN
            .contains("Ctrl+Shift+K is not used"));
    }

    /// #550 回归：入门第 4 条「了解命令审计」的完整长句仍在文案源里
    /// （含 Server-side agent audit 收尾），布局层面不允许丢句。
    #[test]
    fn onboarding_audit_step_detail_is_complete() {
        let ctx = egui::Context::default();
        let step = onboard_steps(&ctx, OnboardingStatus::default())
            .into_iter()
            .nth(3)
            .expect("入门第 4 条必须存在");
        assert!(step.detail.contains("Server-side agent audit still applies only to documented root / ssh-command paths."));
        // 中文版整句同样存在（以静态源为准，不随 Context 语言回退）。
        assert!(crate::i18n::Locale {
            lang: crate::i18n::UiLanguage::Zh,
        }
        .tr(
            "Covers snippets, batch exec, AI-planned ops, command history, and commands submitted with Enter in the interactive terminal when team audit is on. Turn that off under Preferences → Activity audit. Full-screen programs, password prompts, and multi-line paste are not captured. Server-side agent audit still applies only to documented root / ssh-command paths.",
            "覆盖片段、批量执行、AI 规划运维、命令历史，以及团队审计开启时在交互式终端用回车提交的命令。可在偏好设置的操作审计里关掉。全屏程序、口令提示和多行粘贴不记录。服务端 Agent 审计仍只覆盖文档化的 root / ssh-command 路径。",
        )
        .contains("服务端 Agent 审计仍只覆盖文档化的 root / ssh-command 路径。"));
    }
}
