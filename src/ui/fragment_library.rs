//! 命令片段库窗口：新建 / 编辑 / 删除(设计文档 §2)

use std::collections::HashMap;
use std::path::PathBuf;

use crate::ui::file_dialog::FileDialog;
use eframe::egui;

use crate::core::session::SessionConfig;
use crate::core::{
    expand_command_template, expand_rhai_blocks, list_placeholder_keys, merge_rhai_context,
    validate_shortcut, FragmentManager, FragmentMergeReport, FragmentShortcut,
    FragmentShortcutStore, FragmentStats, FragmentVariable, ShortcutConflict, SortBy,
};
use crate::i18n::{self, UiLanguage};
use crate::ui::chrome;
use crate::ui::layout_util::{
    clamp_f32, finite_avail_minus, finite_content_width_inset, fragment_library_window_bounds,
    modal_center_pos, modal_confirm_size,
};

/// 片段库编辑器状态(不与 `FragmentStats` 强绑定便于表单编辑)
#[derive(Clone, Debug, Default)]
pub struct FragmentLibraryState {
    pub open: bool,
    pub search_query: String,
    pub editing_id: Option<String>,
    pub form_title: String,
    pub form_command: String,
    pub form_category: String,
    pub form_tags: String,
    /// 变量表单：(name, description, default_value)
    pub form_variables: Vec<(String, String, String)>,
    pub status_msg: String,
    /// 从 JSON 文件导入片段时是否与现有条目按 id 合并
    pub import_merge: bool,
    /// 点击「➕ 新建」后，在下一帧把焦点落在标题框，避免用户以为没有反应
    focus_title_next_frame: bool,
    /// 正在录制快捷键
    capturing_shortcut: bool,
    /// 表单中的快捷键草稿（未保存）
    form_shortcut: Option<FragmentShortcut>,
    shortcut_error: String,
    /// `MISTTERM_GUI_AUTOMATION=1`：下一帧执行与点「保存」相同的逻辑
    gui_automation_save_requested: bool,
    /// 上次加载或保存时的表单快照；与当前表单不同即视为有未保存更改。
    baseline: FragmentFormSnapshot,
    /// 有未保存更改时，等待三按钮提示确认后要继续的离开动作。
    pending_leave: Option<PendingLeave>,
}

/// #535 锁定文案：对话框标题。
const UNSAVED_CHANGES_TITLE_EN: &str = "Unsaved changes";
const UNSAVED_CHANGES_TITLE_ZH: &str = "有未保存的更改";
/// #535 锁定文案：对话框正文。
const UNSAVED_CHANGES_BODY_EN: &str = "Do you want to save changes to this command snippet?";
const UNSAVED_CHANGES_BODY_ZH: &str = "要保存对这条命令片段的更改吗？";
/// #535 锁定文案：「不保存」按钮。
const DONT_SAVE_EN: &str = "Don't Save";
const DONT_SAVE_ZH: &str = "不保存";

/// 离开当前编辑时要继续的动作（有未保存更改时先弹提示）。
#[derive(Clone, Debug, PartialEq, Eq)]
enum PendingLeave {
    Close,
    SwitchTo(String),
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnsavedPromptChoice {
    Cancel,
    DontSave,
    Save,
}

/// 与编辑区「保存」同一条写入路径的结果。任何非 `Saved` 都不得继续关闭/切换/新建。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SaveFormResult {
    Saved,
    MissingTitleOrCategory,
    ShortcutConflict,
    MissingFragment,
    WriteFailed,
}

impl SaveFormResult {
    fn is_saved(self) -> bool {
        matches!(self, Self::Saved)
    }
}

/// 上次加载或保存时的表单快照，用于 dirty 检测。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct FragmentFormSnapshot {
    title: String,
    command: String,
    category: String,
    tags: String,
    variables: Vec<(String, String, String)>,
    shortcut: Option<FragmentShortcut>,
}

impl FragmentLibraryState {
    pub fn new() -> Self {
        Self {
            import_merge: true,
            ..Self::default()
        }
    }

    fn clear_form(&mut self) {
        self.editing_id = None;
        self.form_title.clear();
        self.form_command.clear();
        self.form_category.clear();
        self.form_tags.clear();
        self.form_variables.clear();
        self.focus_title_next_frame = false;
        self.capturing_shortcut = false;
        self.form_shortcut = None;
        self.shortcut_error.clear();
        self.remember_baseline();
    }

    /// `MISTTERM_GUI_AUTOMATION=1`：打开库并进入「新建」表单（标题下一帧聚焦）。
    pub(crate) fn open_new_for_gui_automation(&mut self) {
        self.open = true;
        self.pending_leave = None;
        self.clear_form();
        self.focus_title_next_frame = true;
        self.status_msg.clear();
    }

    /// `MISTTERM_GUI_AUTOMATION=1`：进入快捷键录制（随后由测试脚本按下目标组合键）。
    pub(crate) fn begin_shortcut_capture_for_gui_automation(&mut self) {
        if !self.open {
            return;
        }
        self.capturing_shortcut = true;
        self.shortcut_error.clear();
    }

    /// `MISTTERM_GUI_AUTOMATION=1`：请求保存当前表单（与点「保存」相同）。
    pub(crate) fn request_save_for_gui_automation(&mut self) {
        if !self.open {
            return;
        }
        self.gui_automation_save_requested = true;
    }

    /// `MISTTERM_GUI_AUTOMATION=1`：关闭片段库窗口。
    pub(crate) fn close_for_gui_automation(&mut self) {
        self.open = false;
        self.capturing_shortcut = false;
        self.pending_leave = None;
    }

    fn load_from_fragment(&mut self, f: &FragmentStats, shortcuts: &FragmentShortcutStore) {
        self.focus_title_next_frame = false;
        self.editing_id = Some(f.id.clone());
        self.form_title = f.title.clone();
        self.form_command = f.command.clone();
        self.form_category = f.category.clone();
        self.form_tags = f.tags.join(", ");
        self.form_variables = f
            .variables
            .iter()
            .map(|v| {
                (
                    v.name.clone(),
                    v.description.clone(),
                    v.default_value.clone().unwrap_or_default(),
                )
            })
            .collect();
        self.form_shortcut = shortcuts.get(&f.id).cloned();
        self.capturing_shortcut = false;
        self.shortcut_error.clear();
        self.remember_baseline();
    }

    fn parse_tags(&self) -> Vec<String> {
        self.form_tags
            .split(&[',', '，', ';', '；'][..])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn form_snapshot(&self) -> FragmentFormSnapshot {
        FragmentFormSnapshot {
            title: self.form_title.clone(),
            command: self.form_command.clone(),
            category: self.form_category.clone(),
            tags: self.form_tags.clone(),
            variables: self.form_variables.clone(),
            shortcut: self.form_shortcut.clone(),
        }
    }

    fn remember_baseline(&mut self) {
        self.baseline = self.form_snapshot();
    }

    fn has_unsaved_changes(&self) -> bool {
        self.form_snapshot() != self.baseline
    }

    /// 若可直接离开返回 `true`；若需先弹出未保存提示则记下动作并返回 `false`。
    fn request_leave(&mut self, action: PendingLeave) -> bool {
        if self.pending_leave.is_some() {
            return false;
        }
        if self.has_unsaved_changes() {
            self.pending_leave = Some(action);
            false
        } else {
            true
        }
    }

    fn begin_new_form(&mut self, ctx: &egui::Context) {
        self.clear_form();
        self.focus_title_next_frame = true;
        self.status_msg = i18n::tr(
            ctx,
            "New fragment: fill in title, category, and command on the right, then Save.",
            "新建片段：请在右侧填写标题、分类与命令，再点「保存」",
        )
        .to_string();
    }

    fn load_fragment_by_id(
        &mut self,
        id: &str,
        manager: &FragmentManager,
        shortcuts: &FragmentShortcutStore,
    ) {
        if let Some(f) = manager.get_by_id(id).cloned() {
            self.load_from_fragment(&f, shortcuts);
        }
    }

    fn restore_baseline(&mut self) {
        self.form_title = self.baseline.title.clone();
        self.form_command = self.baseline.command.clone();
        self.form_category = self.baseline.category.clone();
        self.form_tags = self.baseline.tags.clone();
        self.form_variables = self.baseline.variables.clone();
        self.form_shortcut = self.baseline.shortcut.clone();
        self.capturing_shortcut = false;
        self.shortcut_error.clear();
    }

    fn discard_unsaved_and_leave(
        &mut self,
        action: PendingLeave,
        ctx: &egui::Context,
        manager: &FragmentManager,
        shortcuts: &FragmentShortcutStore,
    ) {
        match action {
            PendingLeave::Close => {
                self.restore_baseline();
                self.open = false;
                self.capturing_shortcut = false;
            }
            PendingLeave::SwitchTo(id) => self.load_fragment_by_id(&id, manager, shortcuts),
            PendingLeave::New => self.begin_new_form(ctx),
        }
    }

    fn continue_leave_after_clean(
        &mut self,
        action: PendingLeave,
        ctx: &egui::Context,
        manager: &FragmentManager,
        shortcuts: &FragmentShortcutStore,
    ) {
        match action {
            PendingLeave::Close => {
                self.open = false;
                self.capturing_shortcut = false;
            }
            PendingLeave::SwitchTo(id) => self.load_fragment_by_id(&id, manager, shortcuts),
            PendingLeave::New => self.begin_new_form(ctx),
        }
    }

    /// 与编辑区「保存」相同的写入逻辑。
    /// `persist_shortcuts` 为 `false` 时只更新内存中的快捷键，供单测避免写到本机配置。
    /// 校验失败或落盘失败时：不继续离开动作，不把这次更改写进 `fragments.json`，
    /// 内存中的片段/快捷键也回滚，避免「看起来已经写成空标题」。
    fn try_save_current_form(
        &mut self,
        ctx: &egui::Context,
        manager: &mut FragmentManager,
        fragment_cfg_path: &PathBuf,
        shortcuts: &mut FragmentShortcutStore,
        persist_shortcuts: bool,
    ) -> SaveFormResult {
        let title = self.form_title.trim().to_string();
        let category = self.form_category.trim().to_string();
        // 与编辑区「保存」按钮的启用条件相同：标题或分类为空则失败，绝不写入。
        if title.is_empty() || category.is_empty() {
            self.status_msg =
                i18n::tr(ctx, "Fill in title and category first", "先填写标题和分类").to_string();
            return SaveFormResult::MissingTitleOrCategory;
        }

        let tags = self.parse_tags();
        let variables: Vec<FragmentVariable> = self
            .form_variables
            .iter()
            .filter(|(name, _, _)| !name.trim().is_empty())
            .map(|(name, desc, default)| FragmentVariable {
                name: name.trim().to_string(),
                description: desc.clone(),
                default_value: if default.is_empty() {
                    None
                } else {
                    Some(default.clone())
                },
            })
            .collect();

        if let Some(sc) = &self.form_shortcut {
            if let Err(err) = validate_shortcut(shortcuts, sc, self.editing_id.as_deref()) {
                self.shortcut_error = shortcut_conflict_message(ctx, &err);
                return SaveFormResult::ShortcutConflict;
            }
        }

        let write_failed = || i18n::tr(ctx, "Failed to write file", "写入文件失败").to_string();

        let was_existing = self.editing_id.is_some();
        let result = if let Some(id) = self.editing_id.clone() {
            let previous = manager.get_by_id(&id).cloned();
            let prev_shortcut = shortcuts.get(&id).cloned();
            let ok = manager.update_fragment_with_vars(
                &id,
                title,
                self.form_command.clone(),
                category,
                tags,
                variables,
            );
            if !ok {
                return SaveFormResult::MissingFragment;
            }
            // 二次拦截：即使前面的校验被改坏，空标题也不得留在 manager 里更不得落盘。
            if manager
                .get_by_id(&id)
                .is_some_and(|f| f.title.trim().is_empty() || f.category.trim().is_empty())
            {
                if let Some(prev) = previous {
                    if let Some(slot) = manager.get_by_id_mut(&id) {
                        *slot = prev;
                    }
                }
                self.status_msg =
                    i18n::tr(ctx, "Fill in title and category first", "先填写标题和分类")
                        .to_string();
                return SaveFormResult::MissingTitleOrCategory;
            }
            assign_form_shortcut(shortcuts, &id, self.form_shortcut.clone(), false);
            if manager.save(fragment_cfg_path).is_ok() {
                if persist_shortcuts {
                    let _ = shortcuts.save();
                }
                SaveFormResult::Saved
            } else {
                if let Some(prev) = previous {
                    if let Some(slot) = manager.get_by_id_mut(&id) {
                        *slot = prev;
                    }
                }
                assign_form_shortcut(shortcuts, &id, prev_shortcut, false);
                self.status_msg = write_failed();
                SaveFormResult::WriteFailed
            }
        } else {
            let added = manager.add_fragment_with_all(
                title,
                self.form_command.clone(),
                category,
                tags,
                variables,
            );
            let new_id = added.id.clone();
            if manager
                .get_by_id(&new_id)
                .is_some_and(|f| f.title.trim().is_empty() || f.category.trim().is_empty())
            {
                manager.remove_fragment(&new_id);
                self.status_msg =
                    i18n::tr(ctx, "Fill in title and category first", "先填写标题和分类")
                        .to_string();
                return SaveFormResult::MissingTitleOrCategory;
            }
            assign_form_shortcut(shortcuts, &new_id, self.form_shortcut.clone(), false);
            self.editing_id = Some(new_id.clone());
            if manager.save(fragment_cfg_path).is_ok() {
                if persist_shortcuts {
                    let _ = shortcuts.save();
                }
                SaveFormResult::Saved
            } else {
                manager.remove_fragment(&new_id);
                shortcuts.clear(&new_id);
                self.editing_id = None;
                self.status_msg = write_failed();
                SaveFormResult::WriteFailed
            }
        };

        if result.is_saved() {
            self.status_msg = if was_existing {
                i18n::tr(ctx, "Saved", "已保存").to_string()
            } else {
                i18n::tr(ctx, "Fragment added", "已添加片段").to_string()
            };
            self.remember_baseline();
        }
        result
    }

    fn apply_unsaved_prompt(
        &mut self,
        choice: UnsavedPromptChoice,
        ctx: &egui::Context,
        manager: &mut FragmentManager,
        fragment_cfg_path: &PathBuf,
        shortcuts: &mut FragmentShortcutStore,
        persist_shortcuts: bool,
    ) -> bool {
        let Some(action) = self.pending_leave.take() else {
            return false;
        };
        match choice {
            UnsavedPromptChoice::Cancel => false,
            UnsavedPromptChoice::DontSave => {
                self.discard_unsaved_and_leave(action, ctx, manager, shortcuts);
                false
            }
            UnsavedPromptChoice::Save => {
                if self
                    .try_save_current_form(
                        ctx,
                        manager,
                        fragment_cfg_path,
                        shortcuts,
                        persist_shortcuts,
                    )
                    .is_saved()
                {
                    self.continue_leave_after_clean(action, ctx, manager, shortcuts);
                    true
                } else {
                    // 保存失败必须留在库里走现有错误提示，不能沿用待处理的关闭/切换/新建。
                    self.open = true;
                    false
                }
            }
        }
    }

    fn show_unsaved_changes_prompt(
        &self,
        ctx: &egui::Context,
        theme: &crate::ui::theme::Theme,
        allow_dismiss: bool,
    ) -> Option<UnsavedPromptChoice> {
        if self.pending_leave.is_none() {
            return None;
        }
        let mut open = true;
        let mut should_close = false;
        let mut choice = None;
        let mut modal_sz = modal_confirm_size(ctx);
        modal_sz.x = modal_sz.x.max(440.0);
        crate::ui::chrome::modal_window("fragment_library_unsaved_prompt", theme, ctx)
            .open(&mut open)
            .default_pos(modal_center_pos(ctx, modal_sz))
            .movable(true)
            .resizable(false)
            .fixed_size(modal_sz)
            .show(ctx, |ui| {
                crate::ui::chrome::modal_content_frame(theme).show(ui, |ui| {
                    if crate::ui::chrome::modal_header_title_only(
                        ui,
                        theme,
                        i18n::tr(ctx, UNSAVED_CHANGES_TITLE_EN, UNSAVED_CHANGES_TITLE_ZH),
                        crate::ui::chrome::modal_title_font_size(theme),
                    ) {
                        should_close = true;
                    }
                    ui.label(
                        egui::RichText::new(i18n::tr(
                            ctx,
                            UNSAVED_CHANGES_BODY_EN,
                            UNSAVED_CHANGES_BODY_ZH,
                        ))
                        .size(theme.font_size_normal())
                        .color(theme.color_body_text_muted()),
                    );
                    ui.add_space(theme.spacing_lg());
                    crate::ui::chrome::modal_footer_actions(ui, theme, |ui, th| {
                        // right-to-left：先加的主按钮在最右侧。
                        if crate::ui::chrome::modal_primary_button(
                            ui,
                            th,
                            i18n::tr(ctx, "Save", "保存"),
                        )
                        .clicked()
                        {
                            choice = Some(UnsavedPromptChoice::Save);
                        }
                        if crate::ui::chrome::modal_secondary_button(
                            ui,
                            th,
                            i18n::tr(ctx, DONT_SAVE_EN, DONT_SAVE_ZH),
                        )
                        .clicked()
                        {
                            choice = Some(UnsavedPromptChoice::DontSave);
                        }
                        if crate::ui::chrome::modal_secondary_button(
                            ui,
                            th,
                            i18n::tr(ctx, "Cancel", "取消"),
                        )
                        .clicked()
                        {
                            choice = Some(UnsavedPromptChoice::Cancel);
                        }
                    });
                });
            });

        if allow_dismiss && choice.is_none() {
            if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                ctx.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
                });
                should_close = true;
            }
            if !open || should_close {
                choice = Some(UnsavedPromptChoice::Cancel);
            }
        }
        choice
    }

    /// 显示窗口；`session_hint` 用于变量预览。返回是否写入了 `fragments.json`。
    pub fn show_window(
        &mut self,
        ctx: &egui::Context,
        manager: &mut FragmentManager,
        sort_by: &mut SortBy,
        fragment_cfg_path: &PathBuf,
        shortcuts: &mut FragmentShortcutStore,
        session_hint: Option<&SessionConfig>,
        theme: &crate::ui::theme::Theme,
    ) -> bool {
        let mut saved = false;
        if !self.open {
            return false;
        }

        let had_pending_leave = self.pending_leave.is_some();
        let mut win_open = self.open;
        let (lib_def, _) = fragment_library_window_bounds(ctx);
        let mut close_via_header = false;
        let lib_sz = egui::vec2(lib_def[0], lib_def[1]);
        crate::ui::chrome::modal_window("fragment_library_modal", theme, ctx)
            .id(egui::Id::unique("mistterm_fragment_library_window"))
            .open(&mut win_open)
            .enabled(self.pending_leave.is_none())
            .default_pos(modal_center_pos(ctx, lib_sz))
            .resizable(false)
            .fixed_size(lib_sz)
            .show(ctx, |ui| {
                let lang = i18n::language(ctx);
                crate::ui::chrome::modal_content_frame(theme).show(ui, |ui| {
                crate::ui::layout_util::with_split_pane_field_text_pad(ui, |ui| {
                if crate::ui::chrome::modal_header(
                    ui,
                    theme,
                    i18n::tr(ctx, "Command fragments", "命令片段库"),
                    crate::ui::chrome::modal_title_font_size(theme),
                ) {
                    close_via_header = true;
                }
                let sw = ctx.content_rect().width().max(360.0);
                let fill_w = finite_content_width_inset(
                    ui,
                    16.0,
                    (sw * 0.52).clamp(420.0, 800.0),
                    (sw * 0.92).min(1200.0),
                );
                ui.set_min_width(fill_w);
                ui.horizontal(|ui| {
                    if crate::ui::chrome::panel_header_new_button_with_label(
                        ui,
                        theme,
                        i18n::tr(ctx, "New", "新建"),
                    )
                        .on_hover_text(i18n::tr(ctx, "New fragment", "新建片段"))
                        .clicked()
                    {
                        if self.request_leave(PendingLeave::New) {
                            self.begin_new_form(ctx);
                        }
                    }
                    ui.separator();
                    let search_w = finite_avail_minus(ui, 10.0, 160.0, 320.0);
                    crate::ui::chrome::search_field(
                        ui,
                        theme,
                        egui::Id::unique("fragment_lib_search"),
                        &mut self.search_query,
                        i18n::tr(ctx, "Title / command / tags", "标题 / 命令 / 标签"),
                        search_w,
                    );
                    ui.separator();
                    if crate::ui::chrome::panel_action_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Upload,
                        i18n::tr(ctx, "Export JSON…", "导出 JSON…"),
                    )
                    .on_hover_text(i18n::tr(
                        ctx,
                        "Save current library to any path",
                        "将当前片段库保存为用户选择的任意路径",
                    ))
                    .clicked()
                    {
                        let stem = format!(
                            "mistterm-fragments-{}",
                            chrono::Utc::now().format("%Y%m%d-%H%M%S")
                        );
                        if let Some(dest) = FileDialog::new()
                            .set_title(i18n::tr(ctx, "Export fragments JSON", "导出片段 JSON"))
                            .add_filter("JSON", &["json"])
                            .set_file_name(format!("{}.json", stem))
                            .save_file()
                        {
                            match manager.save(&dest) {
                                Ok(()) => {
                                    self.status_msg = match lang {
                                        UiLanguage::En => format!("Exported {}", dest.display()),
                                        UiLanguage::Zh => format!("已导出 {}", dest.display()),
                                    };
                                    saved = true;
                                }
                                Err(e) => {
                                    self.status_msg = format!(
                                        "{}{e}",
                                        i18n::tr(ctx, "Export failed: ", "导出失败："),
                                    )
                                }
                            }
                        }
                    }
                    if crate::ui::chrome::panel_action_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Package,
                        i18n::tr(ctx, "Import JSON…", "导入 JSON…"),
                    )
                    .on_hover_text(i18n::tr(
                        ctx,
                        "Merge/replace library from JSON; merge keeps duplicate ids locally",
                        "从文件合并或替换当前库；合并时相同 id 的条目保留本地",
                    ))
                    .clicked()
                    {
                        if let Some(src) =
                            FileDialog::new().add_filter("JSON", &["json"]).pick_file()
                        {
                            let src_label = src.display().to_string();
                            let path = PathBuf::from(&src);
                            match FragmentManager::import_from_json_path(
                                &path,
                                self.import_merge,
                                manager,
                            ) {
                                Ok(FragmentMergeReport {
                                    added,
                                    skipped_duplicate_id,
                                }) => {
                                    if manager.save(fragment_cfg_path).is_ok() {
                                        if self.import_merge {
                                            self.status_msg = match lang {
                                                UiLanguage::En => format!(
                                                    "Merged from {}: +{} skipped {}",
                                                    src_label,
                                                    added,
                                                    skipped_duplicate_id
                                                ),
                                                UiLanguage::Zh => format!(
                                                    "已从 {} 合并：新增 {}，跳过 {}",
                                                    src_label,
                                                    added,
                                                    skipped_duplicate_id
                                                ),
                                            };
                                        } else {
                                            self.status_msg = match lang {
                                                UiLanguage::En => format!(
                                                    "Replaced from {} with {} entries",
                                                    src_label,
                                                    added
                                                ),
                                                UiLanguage::Zh => format!(
                                                    "已从 {} 替换为 {} 条",
                                                    src_label,
                                                    added
                                                ),
                                            };
                                        }
                                        saved = true;
                                    } else {
                                        self.status_msg = i18n::tr(ctx, "Write to config folder failed", "写入配置目录失败").to_string();
                                    }
                                }
                                Err(e) => {
                                    self.status_msg = format!(
                                        "{}{e}",
                                        i18n::tr(ctx, "Import failed: ", "导入失败："),
                                    );
                                }
                            }
                        }
                    }
                    ui.separator();
                    chrome::form_checkbox(ui, theme, &mut self.import_merge, i18n::tr(ctx, "Merge on import", "合并导入"));
                    ui.separator();
                    let sort_icon = crate::ui::icons::fragment_sort_icon(*sort_by);
                    let sort_label = format!(
                        "{}{}",
                        i18n::tr(ui.ctx(), "Sort: ", "排序："),
                        i18n::fragment_sort_chip_short(ui.ctx(), *sort_by),
                    );
                    if crate::ui::chrome::panel_sort_chip(
                        ui,
                        theme,
                        sort_icon,
                        &sort_label,
                        crate::i18n::filter_sort_cycle_hint_fragments(ui.ctx()),
                    )
                    .clicked()
                    {
                        *sort_by = match sort_by {
                            SortBy::UsageCount => SortBy::SuccessRate,
                            SortBy::SuccessRate => SortBy::LastUsed,
                            SortBy::LastUsed => SortBy::Name,
                            SortBy::Name => SortBy::UsageCount,
                        };
                        manager.sort(*sort_by);
                    }
                });
                ui.separator();

                // 主内容区占满窗口剩余高度。分栏行先抵消弹窗左右和下边 16px，再在栏内统一 16px（#536 / #540）。
                chrome::show_split_manager_row_flush_bottom(ui, theme, |ui| {
                    let body_h = ui.available_height().max(180.0);
                    let list_scroll_h = (body_h - 52.0).max(100.0);
                    let row_w = ui.available_width();
                    let left_col = clamp_f32(row_w * 0.355, 120.0, 340.0_f32.min(row_w.max(120.0)));
                    let right_w = (row_w - left_col - theme.size_split_pane_divider_w()).max(200.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        chrome::show_split_manager_pane(
                            ui,
                            theme,
                            left_col,
                            body_h,
                            true,
                            |ui| {
                        ui.set_min_height(body_h);
                        ui.label(egui::RichText::new(i18n::tr(ui.ctx(), "List", "列表")).strong());
                        ui.separator();

                        let results: Vec<&FragmentStats> = if self.search_query.is_empty() {
                            manager.get_all().iter().collect()
                        } else {
                            manager.search(&self.search_query)
                        };

                        egui::ScrollArea::vertical()
                            .id_salt("mistterm_fragment_lib_list_scroll")
                            .max_height(list_scroll_h)
                            .show(ui, |ui| {
                                if results.is_empty() {
                                    let empty = if self.search_query.trim().is_empty() {
                                        i18n::tr(
                                            ui.ctx(),
                                            "No snippets yet. Tap New, fill title, category, and command on the right, then Save.",
                                            "还没有命令片段。点「新建」，在右侧填标题、分类和命令后保存。",
                                        )
                                    } else {
                                        i18n::tr(
                                            ui.ctx(),
                                            "No matching snippets. Try another search or clear the box.",
                                            "没有匹配的片段。试试别的关键词，或清空搜索。",
                                        )
                                    };
                                    ui.label(
                                        egui::RichText::new(empty)
                                            .size(theme.font_size_caption())
                                            .color(theme.text_tertiary()),
                                    );
                                } else {
                                    for f in results {
                                        let selected =
                                            self.editing_id.as_deref() == Some(f.id.as_str());
                                        let label = format!(
                                            "{} · {}",
                                            crate::i18n::fragment_display_title(ctx, f),
                                            crate::i18n::fragment_display_category(ctx, f),
                                        );
                                        if ui
                                            .selectable_label(selected, label)
                                            .on_hover_text(&f.command)
                                            .clicked()
                                            && !selected
                                        {
                                            if self.request_leave(PendingLeave::SwitchTo(
                                                f.id.clone(),
                                            )) {
                                                self.load_from_fragment(f, shortcuts);
                                            }
                                        }
                                    }
                                }
                            });
                        },
                        );
                        chrome::split_pane_divider(ui, theme, body_h);
                        chrome::show_split_manager_pane(
                            ui,
                            theme,
                            right_w,
                            body_h,
                            false,
                            |ui| {
                        ui.set_min_height(body_h);
                        ui.label(egui::RichText::new(i18n::tr(ui.ctx(), "Edit", "编辑")).strong());
                        if self.editing_id.is_none() {
                            egui::Frame::NONE
                                .fill(theme.color_fragment_tag_fill())
                                .inner_margin(egui::Margin::same((theme.spacing_card_x()) as i8))
                                .corner_radius(theme.radius_list_item())
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(i18n::tr(
                                            ui.ctx(),
                                            "New fragment: fill title, category, and command below, then tap Save.",
                                            "新片段：在下面填写标题、分类与命令，完成后点「保存」。",
                                        ))
                                        .size(theme.font_size_medium())
                                        .color(theme.text_primary()),
                                    );
                                });
                            ui.add_space(theme.spacing_sm());
                        }

                        // 表单在列内纵向滚动；高度用布局分配后的剩余空间(优于固定像素)。
                        let scroll_h = ui.available_height().max(120.0);
                        egui::ScrollArea::vertical()
                            .id_salt("mistterm_fragment_lib_form_scroll")
                            .max_height(scroll_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let edit_w = crate::ui::layout_util::finite_content_width(ui);

                                crate::ui::chrome::form_field_label(
                                    ui,
                                    theme,
                                    i18n::tr(ui.ctx(), "Title", "标题"),
                                );
                                let title_resp = crate::ui::chrome::form_singleline_field(
                                    ui,
                                    theme,
                                    egui::Id::unique("fragment_library_form_title"),
                                    &mut self.form_title,
                                    i18n::tr(ui.ctx(), "e.g. disk usage", "例如：查看磁盘占用"),
                                    edit_w,
                                    false,
                                );
                                if self.focus_title_next_frame {
                                    title_resp.request_focus();
                                    self.focus_title_next_frame = false;
                                }
                                crate::ui::chrome::form_field_label(
                                    ui,
                                    theme,
                                    i18n::tr(ui.ctx(), "Category", "分类"),
                                );
                                crate::ui::chrome::form_singleline_field(
                                    ui,
                                    theme,
                                    egui::Id::unique("fragment_library_form_category"),
                                    &mut self.form_category,
                                    i18n::tr(ui.ctx(), "e.g. ops · host", "例如：运维 · 主机"),
                                    edit_w,
                                    false,
                                );
                                crate::ui::chrome::form_field_label(
                                    ui,
                                    theme,
                                    i18n::tr(ui.ctx(), "Tags (comma-separated)", "标签（逗号分隔）"),
                                );
                                crate::ui::chrome::form_singleline_field(
                                    ui,
                                    theme,
                                    egui::Id::unique("fragment_library_form_tags"),
                                    &mut self.form_tags,
                                    i18n::tr(ui.ctx(), "e.g. prod, nginx", "例如：prod, nginx"),
                                    edit_w,
                                    false,
                                );
                                crate::ui::chrome::form_field_label(
                                    ui,
                                    theme,
                                    i18n::tr(ui.ctx(), "Command", "命令"),
                                );
                                ui.label(crate::ui::chrome::rich_caption(
                                    theme,
                                    i18n::tr(
                                        ui.ctx(),
                                        "Placeholders like <host> are fine. Advanced expressions are optional.",
                                        "可用 <host> 等占位符；高级表达式可选，不必填。",
                                    ),
                                ));
                                crate::ui::chrome::form_multiline_field(
                                    ui,
                                    theme,
                                    egui::Id::unique("fragment_library_form_command"),
                                    &mut self.form_command,
                                    edit_w,
                                    5,
                                    false,
                                );

                                crate::ui::chrome::form_field_label(
                                    ui,
                                    theme,
                                    i18n::tr(ui.ctx(), "Shortcut", "快捷键"),
                                );
                                ui.horizontal(|ui| {
                                    let label = self
                                        .form_shortcut
                                        .as_ref()
                                        .map(|s| s.display_label())
                                        .unwrap_or_else(|| {
                                            if self.capturing_shortcut {
                                                i18n::tr(
                                                    ui.ctx(),
                                                    "Press keys…",
                                                    "请按下组合键…",
                                                )
                                                .to_string()
                                            } else {
                                                i18n::tr(ui.ctx(), "None", "无").to_string()
                                            }
                                        });
                                    ui.label(
                                        egui::RichText::new(label)
                                            .monospace()
                                            .size(theme.font_size_ui_control()),
                                    );
                                    let capture_lbl = if self.capturing_shortcut {
                                        i18n::tr(ui.ctx(), "Cancel", "取消录制")
                                    } else {
                                        i18n::tr(ui.ctx(), "Record", "录制")
                                    };
                                    if crate::ui::chrome::panel_action_button_ex(
                                        ui,
                                        theme,
                                        capture_lbl,
                                        true,
                                    )
                                    .clicked()
                                    {
                                        self.capturing_shortcut = !self.capturing_shortcut;
                                        self.shortcut_error.clear();
                                    }
                                    if self.form_shortcut.is_some()
                                        && crate::ui::chrome::panel_action_button_ex(
                                            ui,
                                            theme,
                                            i18n::tr(ui.ctx(), "Clear", "清除"),
                                            true,
                                        )
                                        .clicked()
                                    {
                                        self.form_shortcut = None;
                                        self.capturing_shortcut = false;
                                        self.shortcut_error.clear();
                                    }
                                });
                                if self.capturing_shortcut {
                                    if let Some(sc) = poll_shortcut_capture(ui.ctx()) {
                                        match validate_shortcut(
                                            shortcuts,
                                            &sc,
                                            self.editing_id.as_deref(),
                                        ) {
                                            Ok(()) => {
                                                self.form_shortcut = Some(sc);
                                                self.capturing_shortcut = false;
                                                self.shortcut_error.clear();
                                            }
                                            Err(err) => {
                                                self.shortcut_error = shortcut_conflict_message(
                                                    ui.ctx(),
                                                    &err,
                                                );
                                            }
                                        }
                                    }
                                }
                                if !self.shortcut_error.is_empty() {
                                    ui.label(
                                        egui::RichText::new(&self.shortcut_error)
                                            .size(theme.font_size_caption())
                                            .color(theme.red_color()),
                                    );
                                }
                                ui.label(
                                    egui::RichText::new({
                                        let (en, zh) = ShortcutConflict::rule_hint();
                                        i18n::tr(ui.ctx(), en, zh)
                                    })
                                    .size(theme.font_size_caption())
                                    .color(theme.text_tertiary()),
                                );

                                ui.label(egui::RichText::new(i18n::tr(ui.ctx(), "Variables", "变量定义")).strong());
                                let mut var_to_remove = None;
                                for (idx, (name, desc, default)) in
                                    self.form_variables.iter_mut().enumerate()
                                {
                                    ui.push_id(idx, |ui| {
                                    ui.group(|ui| {
                                        ui.set_width(edit_w + 8.0);
                                        crate::ui::chrome::form_field_label(
                                            ui,
                                            theme,
                                            i18n::tr(ui.ctx(), "Name", "名称"),
                                        );
                                        crate::ui::chrome::form_singleline_field(
                                            ui,
                                            theme,
                                            egui::Id::unique(("frag_var_name", idx)),
                                            name,
                                            "",
                                            edit_w,
                                            false,
                                        );
                                        crate::ui::chrome::form_field_label(
                                            ui,
                                            theme,
                                            i18n::tr(ui.ctx(), "Description", "描述"),
                                        );
                                        crate::ui::chrome::form_singleline_field(
                                            ui,
                                            theme,
                                            egui::Id::unique(("frag_var_desc", idx)),
                                            desc,
                                            "",
                                            edit_w,
                                            false,
                                        );
                                        ui.horizontal(|ui| {
                                            crate::ui::chrome::form_field_label(ui, theme, i18n::tr(ui.ctx(), "Default", "默认"));
                                            crate::ui::chrome::form_singleline_field(
                                                ui,
                                                theme,
                                                egui::Id::unique(("frag_var_default", idx)),
                                                default,
                                                "",
                                                (edit_w - 56.0).max(72.0),
                                                false,
                                            );
                                            if crate::ui::chrome::icon_button(
                                                ui,
                                                theme,
                                                crate::ui::icons::IconId::Trash,
                                                theme.color_body_text_muted(),
                                            )
                                            .on_hover_text(i18n::tr(ctx, "Remove variable", "删除变量"))
                                            .clicked()
                                            {
                                                var_to_remove = Some(idx);
                                            }
                                        });
                                    });
                                    });
                                }
                                if let Some(idx) = var_to_remove {
                                    self.form_variables.remove(idx);
                                }
                                if crate::ui::chrome::panel_action_icon_button(
                                    ui,
                                    theme,
                                    crate::ui::icons::IconId::Plus,
                                    i18n::tr(ui.ctx(), "Add variable", "添加变量"),
                                )
                                .clicked()
                                {
                                    self.form_variables.push((String::new(), String::new(), String::new()));
                                }

                                let keys = list_placeholder_keys(&self.form_command);
                                if !keys.is_empty() {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{}{}",
                                            i18n::tr(ui.ctx(), "Placeholders: ", "占位符："),
                                            keys.join(", ")
                                        ))
                                        .small()
                                        .color(theme.text_tertiary()),
                                    );
                                }

                                let mut preview_map = HashMap::new();
                                for (name, _, def) in &self.form_variables {
                                    let n = name.trim();
                                    if n.is_empty() || def.is_empty() {
                                        continue;
                                    }
                                    preview_map.insert(n.to_string(), def.clone());
                                }
                                let rhai_ctx = merge_rhai_context(session_hint, &preview_map);
                                let after_rhai = match expand_rhai_blocks(&self.form_command, &rhai_ctx) {
                                    Ok(s) => s,
                                    Err(_) => self.form_command.clone(),
                                };
                                let expanded = expand_command_template(
                                    &after_rhai,
                                    session_hint,
                                    &preview_map,
                                );
                                egui::CollapsingHeader::new(i18n::tr(
                                    ctx,
                                    "Preview resolved (session context)",
                                    "预览替换后（当前会话上下文）",
                                ))
                                    .id_salt("mistterm_fragment_lib_preview_expand")
                                    .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(expanded)
                                                .monospace()
                                                .color(theme.green_color()),
                                        )
                                        .wrap(),
                                    );
                                });

                                ui.horizontal(|ui| {
                                    let can_save = !self.form_title.trim().is_empty()
                                        && !self.form_category.trim().is_empty();
                                    let save_resp =
                                        crate::ui::chrome::panel_action_primary_button_with_icon_ex(
                                            ui,
                                            theme,
                                            crate::ui::icons::IconId::Check,
                                            i18n::tr(ctx, "Save", "保存"),
                                            can_save,
                                        );
                                    let save_resp = crate::ui::chrome::disabled_action_with_reason(
                                        save_resp,
                                        can_save,
                                        i18n::tr(
                                            ctx,
                                            "Fill in title and category first",
                                            "先填写标题和分类",
                                        ),
                                    );
                                    let save_clicked = save_resp.clicked()
                                        || self.gui_automation_save_requested;
                                    if self.gui_automation_save_requested {
                                        self.gui_automation_save_requested = false;
                                    }
                                    if save_clicked
                                        && self
                                            .try_save_current_form(
                                                ctx,
                                                manager,
                                                fragment_cfg_path,
                                                shortcuts,
                                                true,
                                            )
                                            .is_saved()
                                    {
                                        saved = true;
                                    }
                                    if crate::ui::chrome::panel_action_icon_button(
                                        ui,
                                        theme,
                                        crate::ui::icons::IconId::Trash,
                                        i18n::tr(ctx, "Delete", "删除"),
                                    )
                                    .clicked() {
                                        if let Some(id) = self.editing_id.clone() {
                                            if manager.remove_fragment(&id)
                                                && manager.save(fragment_cfg_path).is_ok()
                                            {
                                                shortcuts.clear(&id);
                                                let _ = shortcuts.save();
                                                self.clear_form();
                                                self.status_msg =
                                                    i18n::tr(ctx, "Deleted", "已删除").to_string();
                                                saved = true;
                                            }
                                        }
                                    }
                                });
                                if !self.status_msg.is_empty() {
                                    let accent_hint =
                                        self.status_msg.starts_with(i18n::tr(ctx, "New fragment:", "新建片段："));
                                    ui.label(
                                        egui::RichText::new(&self.status_msg)
                                            .size(if accent_hint {
                                                theme.font_size_body()
                                            } else {
                                                theme.font_size_ui_control()
                                            })
                                            .color(if accent_hint {
                                                theme.text_secondary()
                                            } else {
                                                theme.text_tertiary()
                                            }),
                                    );
                                }
                            });
                            },
                        );
                    });
                });
                });
                });
            });

        if close_via_header {
            win_open = false;
        }
        if !win_open {
            if self.request_leave(PendingLeave::Close) {
                self.open = false;
            } else {
                // 有未保存更改：保持库打开，等提示框选择。
                self.open = true;
            }
        } else {
            self.open = true;
        }

        if let Some(choice) = self.show_unsaved_changes_prompt(ctx, theme, had_pending_leave) {
            if self.apply_unsaved_prompt(choice, ctx, manager, fragment_cfg_path, shortcuts, true) {
                saved = true;
            }
        }

        saved
    }
}

fn assign_form_shortcut(
    store: &mut FragmentShortcutStore,
    fragment_id: &str,
    shortcut: Option<FragmentShortcut>,
    persist: bool,
) {
    match shortcut {
        Some(sc) => store.set(fragment_id.to_string(), sc),
        None => {
            store.clear(fragment_id);
        }
    }
    if persist {
        let _ = store.save();
    }
}

fn shortcut_conflict_message(ctx: &egui::Context, err: &ShortcutConflict) -> String {
    let (en, zh) = err.message();
    match i18n::language(ctx) {
        i18n::UiLanguage::Zh => zh,
        _ => en,
    }
}

/// 从当前帧输入捕获一条「按下」的快捷键（忽略单独修饰键）。
fn poll_shortcut_capture(ctx: &egui::Context) -> Option<FragmentShortcut> {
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
                // 忽略单独修饰键事件。egui 0.37 会拆成 ShiftLeft / ShiftRight /
                // ControlLeft / ControlRight / AltLeft / AltRight / SuperLeft /
                // SuperRight，必须一并忽略，否则 ⌘⇧H 会被录成 `⌘ShiftLeft`。
                if crate::core::fragment_shortcuts::is_standalone_modifier_key(&name) {
                    continue;
                }
                if name.is_empty() {
                    continue;
                }
                // Windows/Linux 上 egui 把 Ctrl 同时报成 ctrl 和 command，这里统一成 Ctrl。
                return Some(
                    FragmentShortcut::new(
                        name,
                        modifiers.ctrl,
                        modifiers.shift,
                        modifiers.alt,
                        modifiers.command || modifiers.mac_cmd,
                    )
                    .normalized(),
                );
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{self, Locale, UiLanguage};
    use std::path::PathBuf;

    fn ctx_lang(lang: UiLanguage) -> egui::Context {
        let ctx = egui::Context::default();
        i18n::set_language(&ctx, lang);
        ctx
    }

    fn valid_shortcut() -> FragmentShortcut {
        FragmentShortcut::new("Y", true, true, false, false).normalized()
    }

    fn seed_two_fragments() -> (FragmentManager, String, String) {
        let mut manager = FragmentManager::new();
        let a = manager
            .add_fragment_with_all(
                "Alpha".into(),
                "echo a".into(),
                "cat".into(),
                vec!["t1".into()],
                vec![],
            )
            .id
            .clone();
        let b = manager
            .add_fragment_with_all("Beta".into(), "echo b".into(), "cat".into(), vec![], vec![])
            .id
            .clone();
        (manager, a, b)
    }

    fn load_into(
        state: &mut FragmentLibraryState,
        manager: &FragmentManager,
        shortcuts: &FragmentShortcutStore,
        id: &str,
    ) {
        let frag = manager.get_by_id(id).expect("fragment").clone();
        state.load_from_fragment(&frag, shortcuts);
        state.open = true;
    }

    fn writable_path(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("fragments.json")
    }

    fn unwritable_path(dir: &tempfile::TempDir) -> PathBuf {
        // 把目录本身当作文件路径，写入应当失败。
        dir.path().to_path_buf()
    }

    #[test]
    fn unsaved_prompt_copy_is_locked_zh_and_en() {
        let zh = Locale {
            lang: UiLanguage::Zh,
        };
        assert_eq!(
            zh.tr(UNSAVED_CHANGES_TITLE_EN, UNSAVED_CHANGES_TITLE_ZH),
            "有未保存的更改"
        );
        assert_eq!(
            zh.tr(UNSAVED_CHANGES_BODY_EN, UNSAVED_CHANGES_BODY_ZH),
            "要保存对这条命令片段的更改吗？"
        );
        assert_eq!(zh.tr("Cancel", "取消"), "取消");
        assert_eq!(zh.tr(DONT_SAVE_EN, DONT_SAVE_ZH), "不保存");
        assert_eq!(zh.tr("Save", "保存"), "保存");

        let en = Locale {
            lang: UiLanguage::En,
        };
        assert_eq!(
            en.tr(UNSAVED_CHANGES_TITLE_EN, UNSAVED_CHANGES_TITLE_ZH),
            "Unsaved changes"
        );
        assert_eq!(
            en.tr(UNSAVED_CHANGES_BODY_EN, UNSAVED_CHANGES_BODY_ZH),
            "Do you want to save changes to this command snippet?"
        );
        assert_eq!(en.tr("Cancel", "取消"), "Cancel");
        assert_eq!(en.tr(DONT_SAVE_EN, DONT_SAVE_ZH), "Don't Save");
        assert_eq!(en.tr("Save", "保存"), "Save");

        assert_eq!(UNSAVED_CHANGES_TITLE_ZH, "有未保存的更改");
        assert_eq!(UNSAVED_CHANGES_TITLE_EN, "Unsaved changes");
        assert_eq!(UNSAVED_CHANGES_BODY_ZH, "要保存对这条命令片段的更改吗？");
        assert_eq!(
            UNSAVED_CHANGES_BODY_EN,
            "Do you want to save changes to this command snippet?"
        );
        assert_eq!(DONT_SAVE_ZH, "不保存");
        assert_eq!(DONT_SAVE_EN, "Don't Save");
    }

    #[test]
    fn empty_new_form_is_not_dirty() {
        let state = FragmentLibraryState::new();
        assert!(!state.has_unsaved_changes());
        assert!(state.pending_leave.is_none());
    }

    #[test]
    fn typing_on_new_form_is_dirty_and_clean_after_revert() {
        let mut state = FragmentLibraryState::new();
        state.form_title = "hello".into();
        assert!(state.has_unsaved_changes());
        state.form_title.clear();
        assert!(!state.has_unsaved_changes());
    }

    #[test]
    fn loaded_fragment_is_clean_until_fields_change() {
        let (manager, a, _) = seed_two_fragments();
        let shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        assert!(!state.has_unsaved_changes());

        state.form_title.push('!');
        assert!(state.has_unsaved_changes());
        state.form_title.pop();
        assert!(!state.has_unsaved_changes());

        state.form_command.push('!');
        assert!(state.has_unsaved_changes());
        state.form_command.pop();

        state.form_category.push('!');
        assert!(state.has_unsaved_changes());
        state.form_category.pop();

        state.form_tags.push_str(", extra");
        assert!(state.has_unsaved_changes());
        state.form_tags = "t1".into();
        // load uses `tags.join(", ")` so baseline is "t1"
        assert!(!state.has_unsaved_changes());

        state
            .form_variables
            .push(("n".into(), "d".into(), "v".into()));
        assert!(state.has_unsaved_changes());
        state.form_variables.pop();
        assert!(!state.has_unsaved_changes());

        state.form_shortcut = Some(valid_shortcut());
        assert!(state.has_unsaved_changes());
        state.form_shortcut = None;
        assert!(!state.has_unsaved_changes());
    }

    #[test]
    fn clean_form_leave_paths_do_not_prompt() {
        let (manager, a, b) = seed_two_fragments();
        let shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);

        assert!(state.request_leave(PendingLeave::Close));
        assert!(state.pending_leave.is_none());

        assert!(state.request_leave(PendingLeave::SwitchTo(b.clone())));
        assert!(state.pending_leave.is_none());

        assert!(state.request_leave(PendingLeave::New));
        assert!(state.pending_leave.is_none());
        assert!(!state.has_unsaved_changes());
    }

    #[test]
    fn dirty_form_leave_paths_set_pending_and_do_not_proceed() {
        let (manager, a, b) = seed_two_fragments();
        let shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_title = "Changed".into();

        for action in [
            PendingLeave::Close,
            PendingLeave::SwitchTo(b.clone()),
            PendingLeave::New,
        ] {
            state.pending_leave = None;
            assert!(!state.request_leave(action.clone()));
            assert_eq!(state.pending_leave, Some(action));
            assert!(state.has_unsaved_changes());
        }

        // 已有提示时，不要被新的离开动作覆盖。
        assert!(!state.request_leave(PendingLeave::Close));
        assert_eq!(state.pending_leave, Some(PendingLeave::New));
    }

    #[test]
    fn cancel_keeps_editing_and_discards_nothing() {
        let ctx = ctx_lang(UiLanguage::Zh);
        let (mut manager, a, _) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_title = "Changed".into();
        assert!(!state.request_leave(PendingLeave::Close));

        let dir = tempfile::tempdir().unwrap();
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::Cancel,
            &ctx,
            &mut manager,
            &writable_path(&dir),
            &mut shortcuts,
            false,
        );
        assert!(!saved);
        assert!(state.open);
        assert_eq!(state.form_title, "Changed");
        assert!(state.has_unsaved_changes());
        assert!(state.pending_leave.is_none());
        assert_eq!(manager.get_by_id(&a).unwrap().title, "Alpha");
    }

    #[test]
    fn dont_save_on_close_discards_and_closes() {
        let ctx = ctx_lang(UiLanguage::Zh);
        let (mut manager, a, _) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_title = "Changed".into();
        state.form_shortcut = Some(valid_shortcut());
        assert!(!state.request_leave(PendingLeave::Close));

        let dir = tempfile::tempdir().unwrap();
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::DontSave,
            &ctx,
            &mut manager,
            &writable_path(&dir),
            &mut shortcuts,
            false,
        );
        assert!(!saved);
        assert!(!state.open);
        assert_eq!(state.form_title, "Alpha");
        assert!(state.form_shortcut.is_none());
        assert!(!state.has_unsaved_changes());
        assert_eq!(manager.get_by_id(&a).unwrap().title, "Alpha");
        assert!(shortcuts.get(&a).is_none());
    }

    #[test]
    fn dont_save_on_switch_loads_the_other_fragment() {
        let ctx = ctx_lang(UiLanguage::En);
        let (mut manager, a, b) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_title = "Changed".into();
        assert!(!state.request_leave(PendingLeave::SwitchTo(b.clone())));

        let dir = tempfile::tempdir().unwrap();
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::DontSave,
            &ctx,
            &mut manager,
            &writable_path(&dir),
            &mut shortcuts,
            false,
        );
        assert!(!saved);
        assert!(state.open);
        assert_eq!(state.editing_id.as_deref(), Some(b.as_str()));
        assert_eq!(state.form_title, "Beta");
        assert!(!state.has_unsaved_changes());
        assert_eq!(manager.get_by_id(&a).unwrap().title, "Alpha");
    }

    #[test]
    fn dont_save_on_new_clears_form() {
        let ctx = ctx_lang(UiLanguage::Zh);
        let (mut manager, a, _) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_title = "Changed".into();
        assert!(!state.request_leave(PendingLeave::New));

        let dir = tempfile::tempdir().unwrap();
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::DontSave,
            &ctx,
            &mut manager,
            &writable_path(&dir),
            &mut shortcuts,
            false,
        );
        assert!(!saved);
        assert!(state.open);
        assert!(state.editing_id.is_none());
        assert!(state.form_title.is_empty());
        assert!(!state.has_unsaved_changes());
        assert!(state.focus_title_next_frame);
        assert_eq!(manager.get_by_id(&a).unwrap().title, "Alpha");
    }

    #[test]
    fn save_success_then_close_persists_and_closes() {
        let ctx = ctx_lang(UiLanguage::Zh);
        let (mut manager, a, _) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_title = "Changed".into();
        state.form_shortcut = Some(valid_shortcut());
        assert!(!state.request_leave(PendingLeave::Close));

        let dir = tempfile::tempdir().unwrap();
        let path = writable_path(&dir);
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::Save,
            &ctx,
            &mut manager,
            &path,
            &mut shortcuts,
            false,
        );
        assert!(saved);
        assert!(!state.open);
        assert_eq!(manager.get_by_id(&a).unwrap().title, "Changed");
        assert_eq!(shortcuts.get(&a), Some(&valid_shortcut()));
        let reloaded = FragmentManager::load(&path).expect("reload");
        assert_eq!(reloaded.get_by_id(&a).unwrap().title, "Changed");
        assert_eq!(state.status_msg, "已保存");
    }

    #[test]
    fn save_success_then_switch_persists_and_loads_other() {
        let ctx = ctx_lang(UiLanguage::En);
        let (mut manager, a, b) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_command = "echo changed".into();
        assert!(!state.request_leave(PendingLeave::SwitchTo(b.clone())));

        let dir = tempfile::tempdir().unwrap();
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::Save,
            &ctx,
            &mut manager,
            &writable_path(&dir),
            &mut shortcuts,
            false,
        );
        assert!(saved);
        assert!(state.open);
        assert_eq!(manager.get_by_id(&a).unwrap().command, "echo changed");
        assert_eq!(state.editing_id.as_deref(), Some(b.as_str()));
        assert_eq!(state.form_title, "Beta");
        assert!(!state.has_unsaved_changes());
        assert_eq!(state.status_msg, "Saved");
    }

    #[test]
    fn save_success_then_new_persists_and_starts_blank_form() {
        let ctx = ctx_lang(UiLanguage::Zh);
        let (mut manager, a, _) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_category = "ops".into();
        assert!(!state.request_leave(PendingLeave::New));

        let dir = tempfile::tempdir().unwrap();
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::Save,
            &ctx,
            &mut manager,
            &writable_path(&dir),
            &mut shortcuts,
            false,
        );
        assert!(saved);
        assert!(state.open);
        assert_eq!(manager.get_by_id(&a).unwrap().category, "ops");
        assert!(state.editing_id.is_none());
        assert!(state.form_title.is_empty());
        assert!(!state.has_unsaved_changes());
        assert!(state.focus_title_next_frame);
    }

    fn assert_not_written_empty_and_stays_open(
        ctx: &egui::Context,
        state: &mut FragmentLibraryState,
        manager: &mut FragmentManager,
        shortcuts: &mut FragmentShortcutStore,
        id: &str,
        original_title: &str,
        original_category: &str,
        path: &PathBuf,
        expected_status: &str,
    ) {
        // 模拟界面里点了提示「保存」：即使上一拍误把库标成关闭，失败也必须重新打开。
        state.open = false;
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::Save,
            ctx,
            manager,
            path,
            shortcuts,
            false,
        );
        assert!(!saved, "empty/invalid save must not report success");
        assert!(state.open, "library must stay open on save failure");
        assert_eq!(manager.get_by_id(id).unwrap().title, original_title);
        assert_eq!(manager.get_by_id(id).unwrap().category, original_category);
        assert_eq!(state.status_msg, expected_status);
        assert!(state.has_unsaved_changes());
        assert!(state.pending_leave.is_none());
        if path.is_file() {
            let reloaded = FragmentManager::load(path).expect("reload saved file");
            let loaded = reloaded.get_by_id(id).expect("id still present");
            assert_eq!(
                loaded.title, original_title,
                "empty title must not be persisted"
            );
            assert_eq!(loaded.category, original_category);
            assert!(!loaded.title.trim().is_empty());
        }
    }

    #[test]
    fn save_from_prompt_with_cleared_title_does_not_write_or_close() {
        let ctx = ctx_lang(UiLanguage::Zh);
        let (mut manager, a, _) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        let dir = tempfile::tempdir().unwrap();
        let path = writable_path(&dir);
        manager.save(&path).expect("seed file");

        state.form_title.clear();
        assert!(state.has_unsaved_changes());
        assert!(!state.request_leave(PendingLeave::Close));

        assert_not_written_empty_and_stays_open(
            &ctx,
            &mut state,
            &mut manager,
            &mut shortcuts,
            &a,
            "Alpha",
            "cat",
            &path,
            "先填写标题和分类",
        );
        assert_eq!(state.form_title, "");
        assert_eq!(
            state.try_save_current_form(&ctx, &mut manager, &path, &mut shortcuts, false),
            SaveFormResult::MissingTitleOrCategory,
        );
    }

    #[test]
    fn save_from_prompt_with_cleared_title_on_switch_or_new_stays() {
        let ctx = ctx_lang(UiLanguage::En);
        let (manager_src, a, b) = seed_two_fragments();
        let dir = tempfile::tempdir().unwrap();
        let path = writable_path(&dir);
        for action in [PendingLeave::SwitchTo(b.clone()), PendingLeave::New] {
            let mut manager = manager_src.clone();
            manager.save(&path).expect("seed file");
            let mut shortcuts = FragmentShortcutStore::default();
            let mut state = FragmentLibraryState::new();
            load_into(&mut state, &manager, &shortcuts, &a);
            state.form_title.clear();
            assert!(!state.request_leave(action));
            assert_not_written_empty_and_stays_open(
                &ctx,
                &mut state,
                &mut manager,
                &mut shortcuts,
                &a,
                "Alpha",
                "cat",
                &path,
                "Fill in title and category first",
            );
            assert_eq!(state.editing_id.as_deref(), Some(a.as_str()));
        }
    }

    #[test]
    fn save_from_prompt_with_cleared_category_does_not_write_or_close() {
        let ctx = ctx_lang(UiLanguage::Zh);
        let (mut manager, a, _) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        let dir = tempfile::tempdir().unwrap();
        let path = writable_path(&dir);
        manager.save(&path).expect("seed file");

        state.form_category.clear();
        assert!(!state.request_leave(PendingLeave::Close));
        assert_not_written_empty_and_stays_open(
            &ctx,
            &mut state,
            &mut manager,
            &mut shortcuts,
            &a,
            "Alpha",
            "cat",
            &path,
            "先填写标题和分类",
        );
    }

    #[test]
    fn save_fails_on_empty_title_and_stays_in_library() {
        // 保留原用例名，覆盖「清空标题后从提示点保存」。
        let ctx = ctx_lang(UiLanguage::Zh);
        let (mut manager, a, _) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_title.clear();
        assert!(!state.request_leave(PendingLeave::Close));

        let dir = tempfile::tempdir().unwrap();
        let path = writable_path(&dir);
        manager.save(&path).expect("seed file");
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::Save,
            &ctx,
            &mut manager,
            &path,
            &mut shortcuts,
            false,
        );
        assert!(!saved);
        assert!(state.open);
        assert_eq!(manager.get_by_id(&a).unwrap().title, "Alpha");
        assert_eq!(state.status_msg, "先填写标题和分类");
        assert!(state.has_unsaved_changes());
        assert!(state.pending_leave.is_none());
        let reloaded = FragmentManager::load(&path).expect("reload");
        assert_eq!(reloaded.get_by_id(&a).unwrap().title, "Alpha");
    }

    #[test]
    fn save_fails_on_shortcut_conflict_and_stays() {
        let ctx = ctx_lang(UiLanguage::En);
        let (mut manager, a, b) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        shortcuts.set(a.clone(), valid_shortcut());
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &b);
        state.form_shortcut = Some(valid_shortcut());
        assert!(!state.request_leave(PendingLeave::New));

        let dir = tempfile::tempdir().unwrap();
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::Save,
            &ctx,
            &mut manager,
            &writable_path(&dir),
            &mut shortcuts,
            false,
        );
        assert!(!saved);
        assert!(state.open);
        assert_eq!(state.editing_id.as_deref(), Some(b.as_str()));
        assert!(shortcuts.get(&b).is_none());
        assert!(!state.shortcut_error.is_empty());
        assert!(state.has_unsaved_changes());
        assert!(state.pending_leave.is_none());
    }

    #[test]
    fn save_fails_on_file_write_and_stays() {
        let ctx = ctx_lang(UiLanguage::Zh);
        let (mut manager, a, _) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_title = "Changed".into();
        assert!(!state.request_leave(PendingLeave::Close));

        let dir = tempfile::tempdir().unwrap();
        let saved = state.apply_unsaved_prompt(
            UnsavedPromptChoice::Save,
            &ctx,
            &mut manager,
            &unwritable_path(&dir),
            &mut shortcuts,
            false,
        );
        assert!(!saved);
        assert!(state.open);
        assert_eq!(state.status_msg, "写入文件失败");
        // 落盘失败必须回滚内存，不能把未完成的更改留在 manager 里。
        assert_eq!(manager.get_by_id(&a).unwrap().title, "Alpha");
        assert!(state.has_unsaved_changes());
        assert!(state.pending_leave.is_none());
        assert_eq!(state.form_title, "Changed");
        assert!(state.open);
    }

    #[test]
    fn editor_save_clears_dirty_without_prompt() {
        let ctx = ctx_lang(UiLanguage::En);
        let (mut manager, a, _) = seed_two_fragments();
        let mut shortcuts = FragmentShortcutStore::default();
        let mut state = FragmentLibraryState::new();
        load_into(&mut state, &manager, &shortcuts, &a);
        state.form_title = "Saved title".into();
        let dir = tempfile::tempdir().unwrap();
        assert!(state
            .try_save_current_form(
                &ctx,
                &mut manager,
                &writable_path(&dir),
                &mut shortcuts,
                false,
            )
            .is_saved());
        assert!(!state.has_unsaved_changes());
        assert!(state.request_leave(PendingLeave::Close));
        assert!(state.pending_leave.is_none());
    }

    #[test]
    fn no_prompt_when_new_form_has_no_edits() {
        let mut state = FragmentLibraryState::new();
        state.open = true;
        state.clear_form();
        assert!(!state.has_unsaved_changes());
        assert!(state.request_leave(PendingLeave::Close));
        assert!(state.request_leave(PendingLeave::New));
    }
}
