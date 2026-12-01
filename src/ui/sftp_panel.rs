//! SFTP 侧栏：本地 / 远端双栏文件浏览，表格式列表，经 shell 泵队列传输。

#[path = "sftp_file_table.rs"]
mod sftp_file_table;
#[path = "sftp_xfer.rs"]
mod sftp_xfer;
#[path = "sftp_bookmarks.rs"]
mod sftp_bookmarks;
#[path = "sftp_tree.rs"]
mod sftp_tree;
#[path = "sftp_select.rs"]
mod sftp_select;
#[path = "sftp_diff_ui.rs"]
mod sftp_diff_ui;

use crate::core::sftp_diff::{
    check_dest_rel, check_local_rel, compare_snapshots, directory_rels, join_local, join_remote,
    mkdir_local_nofollow, plan_sync, walk_local_diff, DestCheck, FsNode, SyncDirection, WalkOutcome,
};
use crate::core::{AuditCategory, AuditEvent, AuditLogger, AuditOutcome};
use crate::i18n::UiLanguage;
use crate::ssh::{
    RemoteNode, SftpClient, SftpEntry, SshSessionHandle, TransferProgress, TransferResult,
    WriteMode,
};
use crate::ui::layout_util;
use crate::ui::terminal::TerminalView;
use crate::ui::theme::Theme;
use chrono::Utc;
use eframe::egui::{self, Sense};
use crate::ui::file_dialog::FileDialog;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use sftp_file_table::{
    FileSortState, FileTableCols, LocalEntry, classify_file_kind, file_row_tooltip,
    format_file_mtime, format_file_mtime_compact, paint_file_table_header, paint_file_table_row,
    sort_local_entries, sort_remote_entries, system_time_to_utc,
};
use sftp_bookmarks::SftpBookmarkStore;
use sftp_diff_ui::{
    collect_remote_diff, default_checks, format_existing_note, format_skip_note, paint_dir_diff,
    DiffPhase, DiffPrepOutcome, DiffScanOutcome, DiffUiAction, DirDiffUi,
};
use sftp_select::SelectionSet;
use sftp_tree::{collect_local_tree, looks_like_text_name, preview_needs_confirm};
use sftp_xfer::{
    format_bytes, paint_xfer_strip, resolve_write_mode_mtime, OverwritePolicy,
    XferKind, XferQueue, XferState, XferStripAction,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Bottom flux transfer strip height reserved under the dual panes (points).
/// Layout: top pad 4 + track hit 8 + status row (~22) + host row (~16)
/// + two `item_spacing.y` (theme default 8) ≈ 66; 72 leaves a small margin so
/// the green-dot host line is not clipped under the file lists.
const FLUX_XFER_STRIP_RESERVE: f32 = 72.0;

enum SftpJobResult {
    Listed {
        dir: PathBuf,
        result: Result<Vec<SftpEntry>, String>,
    },
    Msg(Result<String, String>),
    TransferDone {
        id: u64,
        kind: XferKind,
        remote: PathBuf,
        result: Result<TransferResult, String>,
    },
    UploadTreeReady {
        files: Vec<(PathBuf, PathBuf)>,
    },
    DownloadTreeReady {
        files: Vec<(PathBuf, PathBuf)>,
    },
    TreeCollectErr(String),
    DiffScan {
        gen: u64,
        outcome: DiffScanOutcome,
    },
    DiffPrep {
        gen: u64,
        outcome: DiffPrepOutcome,
    },
    RemoveMany(Result<String, String>),
    ChmodDone(Result<String, String>),
    EditPrepared {
        remote: PathBuf,
        track_edits: bool,
        result: Result<(PathBuf, u64, u64), String>,
    },
    EditConflictCheck {
        remote: PathBuf,
        local: PathBuf,
        session_size: u64,
        session_mtime: u64,
        result: Result<(u64, u64), String>,
    },
}

#[derive(Clone)]
struct RemoteEditSession {
    remote: PathBuf,
    local: PathBuf,
    remote_size: u64,
    remote_mtime: u64,
    local_mtime_at_open: Option<std::time::SystemTime>,
}

#[derive(Clone)]
enum PendingDeletePrompt {
    One(PathBuf),
    Many(Vec<PathBuf>),
}

/// 传输目标已存在时的待确认操作。
enum PendingOverwrite {
    Upload {
        remote: PathBuf,
        local: PathBuf,
        source_size: u64,
        dest_size: u64,
    },
    Download {
        remote: PathBuf,
        local: PathBuf,
        source_size: u64,
        dest_size: u64,
    },
    UploadMany {
        cwd: PathBuf,
        locals: Vec<PathBuf>,
        conflict_names: Vec<String>,
    },
}

struct XferProgressEvent {
    id: u64,
    done: u64,
    total: u64,
}

pub struct SftpPanel {
    /// 远端当前目录
    cwd: PathBuf,
    entries: Vec<SftpEntry>,
    path_edit: String,
    remote_selected: SelectionSet,
    /// 本机当前目录
    local_cwd: PathBuf,
    local_entries: Vec<LocalEntry>,
    local_path_edit: String,
    local_selected: SelectionSet,
    local_filter: String,
    remote_filter: String,
    bookmarks: SftpBookmarkStore,
    host_key: String,
    remote_edit: Option<RemoteEditSession>,
    edit_dirty: bool,
    pending_edit_upload: Option<(PathBuf, PathBuf)>,
    pending_edit_conflict: Option<(PathBuf, PathBuf)>,
    show_chmod_dialog: bool,
    chmod_octal: String,
    chmod_recursive: bool,
    pending_chmod_recursive_confirm: bool,
    tree_cancel: Option<Arc<AtomicBool>>,
    tree_busy: bool,
    deferred_upload_files: Vec<(PathBuf, PathBuf)>,
    deferred_download_files: Vec<(PathBuf, PathBuf)>,
    local_list_err: Option<String>,
    list_err: Option<String>,
    /// 待写入底栏 `status_message` 的成功/失败提示(不在面板内渲染)。
    pending_status_ok: Option<String>,
    /// 提醒类状态(如默认本地目录不存在已回落)，以警告 Toast 显示。
    pending_status_warn: Option<String>,
    /// 本次运行中每台主机最后浏览的本机目录（切标签/重开面板时恢复）；偏好修改后清空。
    last_local_by_host: std::collections::HashMap<String, PathBuf>,
    last_local_generation: u64,
    pending_status_err: Option<String>,
    busy: bool,
    rx: Option<Receiver<SftpJobResult>>,
    /// 传输进度（与 SessionJob 并行试投，UI 每帧 drain）。
    xfer_progress_rx: Option<Receiver<XferProgressEvent>>,
    xfer: XferQueue,
    mkdir_name: String,
    show_mkdir_dialog: bool,
    pending_delete: Option<PendingDeletePrompt>,
    /// 大文件打开前的确认（先下载到临时文件再显示）。
    pending_large_open: Option<SftpEntry>,
    pending_overwrite: Option<PendingOverwrite>,
    show_rename_dialog: bool,
    rename_from: Option<PathBuf>,
    rename_name: String,
    pending_refresh_after_op: bool,
    /// 面板打开后与切换标签时为 true，触发一次列表加载
    pending_auto_list: bool,
    /// 后台操作成功后待写入审计
    pending_audit: Option<(&'static str, String)>,
    /// GUI 自动化：busy 时延后的下载任务
    deferred_gui_download: Option<(PathBuf, PathBuf)>,
    /// 右 dock 槽位(用于 Central 之后前景重绘)
    last_panel_slot_rect: Option<egui::Rect>,
    local_sort: FileSortState,
    remote_sort: FileSortState,
    local_path_editing: bool,
    remote_path_editing: bool,
    /// #350：本机/无 SSH 空态 CTA。
    pending_ssh_cta: Option<crate::ui::chrome::RightDockSshGateAction>,
    pending_terminal_cmd: Option<String>,
    flux_details_open: bool,
    diff: DirDiffUi,
}

impl Default for SftpPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl SftpPanel {
    /// 右 dock 正文区可用宽(与其它侧栏并排时须随槽位收缩)。
    fn dock_field_width(ui: &mut egui::Ui) -> f32 {
        layout_util::set_width_to_available(ui);
        layout_util::finite_content_width_inset(ui, 0.0, 64.0, ui.available_width())
    }

    fn begin_dock_row(ui: &mut egui::Ui) -> f32 {
        layout_util::set_width_to_available(ui);
        let w = ui.available_width();
        ui.set_max_width(w);
        w
    }

    /// 本机单选且为文件 → (远端目标路径, 本机源路径)。
    fn local_upload_job(&self) -> Option<(PathBuf, PathBuf)> {
        if self.local_selected.len() != 1 {
            return None;
        }
        let p = self.local_selected.primary()?.clone();
        self.local_entries
            .iter()
            .find(|e| e.path == p && !e.is_dir)
            .map(|e| (self.cwd.join(&e.name), e.path.clone()))
    }

    /// 远端单选且为文件 → (远端源路径, 本机目标路径)。
    fn remote_download_job(&self) -> Option<(PathBuf, PathBuf)> {
        if self.remote_selected.len() != 1 {
            return None;
        }
        let p = self.remote_selected.primary()?.clone();
        self.entries
            .iter()
            .find(|e| e.path == p && !e.is_dir)
            .map(|e| (e.path.clone(), self.local_cwd.join(&e.name)))
    }

    fn has_local_upload_selection(&self) -> bool {
        !self.busy && !self.tree_busy && !self.local_selected.is_empty()
    }

    fn has_remote_download_selection(&self) -> bool {
        !self.busy && !self.tree_busy && !self.remote_selected.is_empty()
    }

    fn filtered_local_entries(&self) -> Vec<&LocalEntry> {
        let f = self.local_filter.trim().to_lowercase();
        self.local_entries
            .iter()
            .filter(|e| f.is_empty() || e.name.to_lowercase().contains(&f))
            .collect()
    }

    fn filtered_remote_entries(&self) -> Vec<&SftpEntry> {
        let f = self.remote_filter.trim().to_lowercase();
        self.entries
            .iter()
            .filter(|e| f.is_empty() || e.name.to_lowercase().contains(&f))
            .collect()
    }

    #[allow(dead_code)] // 供后续快捷键/批量操作复用
    fn visible_local_paths(&self) -> Vec<PathBuf> {
        self.filtered_local_entries()
            .into_iter()
            .map(|e| e.path.clone())
            .collect()
    }

    #[allow(dead_code)]
    fn visible_remote_paths(&self) -> Vec<PathBuf> {
        self.filtered_remote_entries()
            .into_iter()
            .map(|e| e.path.clone())
            .collect()
    }

    fn sync_local_selection_after_list(&mut self) {
        let visible: std::collections::HashSet<_> =
            self.local_entries.iter().map(|e| e.path.clone()).collect();
        self.local_selected
            .items
            .retain(|p| visible.contains(p));
        if self.local_selected.anchor.as_ref().is_some_and(|a| !visible.contains(a)) {
            self.local_selected.anchor = self.local_selected.items.iter().next().cloned();
        }
    }

    fn sync_remote_selection_after_list(&mut self) {
        let visible: std::collections::HashSet<_> =
            self.entries.iter().map(|e| e.path.clone()).collect();
        self.remote_selected
            .items
            .retain(|p| visible.contains(p));
        if self.remote_selected.anchor.as_ref().is_some_and(|a| !visible.contains(a)) {
            self.remote_selected.anchor = self.remote_selected.items.iter().next().cloned();
        }
    }

    fn parse_octal_mode(input: &str) -> Option<u32> {
        let s = input.trim();
        if s.is_empty() {
            return None;
        }
        u32::from_str_radix(s, 8).ok().map(|m| m & 0o777)
    }

    fn permissions_display_to_octal(perm: &str) -> Option<String> {
        let triplet = if perm.len() >= 10 {
            &perm[1..10]
        } else if perm.len() == 9 {
            perm
        } else {
            return None;
        };
        if triplet.len() != 9 {
            return None;
        }
        let mut mode = 0u32;
        for (i, c) in triplet.chars().enumerate() {
            let bit = match c {
                'r' if i % 3 == 0 => 4,
                'w' if i % 3 == 1 => 2,
                'x' if i % 3 == 2 => 1,
                '-' => 0,
                _ => return None,
            };
            let shift = 6 - (i / 3) * 3 - (2 - i % 3);
            mode |= bit << shift;
        }
        Some(format!("{mode:o}"))
    }

    fn edit_temp_path(remote: &Path, name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("mistterm_sftp_edit");
        let _ = std::fs::create_dir_all(&dir);
        let safe: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let stem = if safe.is_empty() { "edit.txt".into() } else { safe };
        let mut path = dir.join(&stem);
        if path.exists() {
            let hash = format!("{:x}", remote.to_string_lossy().len());
            path = dir.join(format!("{stem}.{hash}"));
        }
        path
    }

    fn poll_remote_edit(&mut self) {
        let Some(session) = self.remote_edit.as_ref() else {
            self.edit_dirty = false;
            return;
        };
        let Ok(meta) = std::fs::metadata(&session.local) else {
            return;
        };
        let Ok(m) = meta.modified() else {
            return;
        };
        self.edit_dirty = session
            .local_mtime_at_open
            .map(|open| m != open)
            .unwrap_or(true);
    }

    fn upload_selected_local(&mut self, handle: &SshSessionHandle, ctx: &egui::Context) {
        let roots: Vec<PathBuf> = self.local_selected.paths_vec();
        if roots.is_empty() {
            return;
        }
        let needs_tree = roots.len() > 1
            || roots.iter().any(|p| {
                self.local_entries
                    .iter()
                    .find(|e| e.path == *p)
                    .is_some_and(|e| e.is_dir)
                    || p.is_dir()
            });
        if !needs_tree {
            if roots.len() == 1 {
                if let Some((r, l)) = self.local_upload_job() {
                    self.request_upload(handle, r, l, ctx);
                    return;
                }
            }
            self.request_upload_many(handle, self.cwd.clone(), roots, ctx);
            return;
        }
        self.spawn_collect_local_upload(handle, roots, self.cwd.clone(), ctx);
    }

    fn download_selected_remote(&mut self, handle: &SshSessionHandle, ctx: &egui::Context) {
        let roots: Vec<PathBuf> = self.remote_selected.paths_vec();
        if roots.is_empty() {
            return;
        }
        let all_files = roots.iter().all(|p| {
            self.entries.iter().any(|e| e.path == *p && !e.is_dir)
        });
        if roots.len() == 1 && all_files {
            if let Some((r, l)) = self.remote_download_job() {
                self.request_download(handle, r, l, ctx);
                return;
            }
        }
        self.spawn_collect_remote_download(handle, roots, self.local_cwd.clone(), ctx);
    }

    fn spawn_collect_local_upload(
        &mut self,
        handle: &SshSessionHandle,
        roots: Vec<PathBuf>,
        remote_base: PathBuf,
        ctx: &egui::Context,
    ) {
        if self.busy || self.rx.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.tree_cancel = Some(cancel.clone());
        self.tree_busy = true;
        self.busy = true;
        self.enqueue(handle, ctx, move |session| {
            let outcome = (|| -> Result<Vec<(PathBuf, PathBuf)>, String> {
                let mut files = Vec::new();
                let mut mkdirs = Vec::new();
                for root in roots {
                    for (local, rel, empty) in collect_local_tree(&root, Some(&cancel))? {
                        let remote = remote_base.join(&rel);
                        if empty {
                            mkdirs.push(remote);
                        } else {
                            files.push((local, remote));
                        }
                    }
                }
                let client = SftpClient::new(session)?;
                for d in mkdirs {
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(Vec::new());
                    }
                    client.mkdir_p(&d)?;
                }
                Ok(files)
            })();
            match outcome {
                Ok(files) => SftpJobResult::UploadTreeReady { files },
                Err(e) => SftpJobResult::TreeCollectErr(e),
            }
        });
    }

    fn spawn_collect_remote_download(
        &mut self,
        handle: &SshSessionHandle,
        roots: Vec<PathBuf>,
        local_base: PathBuf,
        ctx: &egui::Context,
    ) {
        if self.busy || self.rx.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.tree_cancel = Some(cancel.clone());
        self.tree_busy = true;
        self.busy = true;
        self.enqueue(handle, ctx, move |session| {
            let outcome = (|| -> Result<Vec<(PathBuf, PathBuf)>, String> {
                let client = SftpClient::new(session)?;
                let mut files = Vec::new();
                let mut local_mkdirs = Vec::new();
                for root in roots {
                    for (remote, rel, empty) in client.collect_tree(&root, Some(&cancel))? {
                        let local = local_base.join(&rel);
                        if empty {
                            local_mkdirs.push(local);
                        } else {
                            files.push((remote, local));
                        }
                    }
                }
                for d in local_mkdirs {
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(Vec::new());
                    }
                    std::fs::create_dir_all(&d)
                        .map_err(|e| format!("mkdir {}: {e}", d.display()))?;
                }
                Ok(files)
            })();
            match outcome {
                Ok(files) => SftpJobResult::DownloadTreeReady { files },
                Err(e) => SftpJobResult::TreeCollectErr(e),
            }
        });
    }

    fn cancel_tree_collect(&mut self) {
        if let Some(c) = &self.tree_cancel {
            c.store(true, Ordering::Relaxed);
        }
    }

    fn open_dir_diff(&mut self, handle: &SshSessionHandle, ctx: &egui::Context) {
        if self.busy || self.rx.is_some() {
            self.pending_status_warn = Some(
                crate::i18n::tr(
                    ctx,
                    "Please wait for the current SFTP operation to finish.",
                    "请等待当前 SFTP 操作完成后再试。",
                )
                .to_string(),
            );
            return;
        }
        if !self.local_cwd.is_dir() {
            self.pending_status_err = Some(
                crate::i18n::tr(ctx, "Local path is not a folder.", "本机路径不是文件夹。")
                    .to_string(),
            );
            return;
        }
        self.diff.open = true;
        self.diff.local_root = self.local_cwd.clone();
        self.diff.remote_root = self.cwd.clone();
        self.diff.error = None;
        self.diff.skip_note = None;
        self.start_dir_diff_scan(handle, ctx);
    }

    fn start_dir_diff_scan(&mut self, handle: &SshSessionHandle, ctx: &egui::Context) {
        if self.busy || self.rx.is_some() {
            self.pending_status_warn = Some(
                crate::i18n::tr(
                    ctx,
                    "Please wait for the current SFTP operation to finish.",
                    "请等待当前 SFTP 操作完成后再试。",
                )
                .to_string(),
            );
            return;
        }
        self.diff.scan_gen = self.diff.scan_gen.wrapping_add(1);
        let gen = self.diff.scan_gen;
        let local_root = self.diff.local_root.clone();
        let remote_root = self.diff.remote_root.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let scanned = Arc::new(AtomicU64::new(0));
        self.diff.cancel = Some(cancel.clone());
        self.diff.scanned = scanned.clone();
        self.diff.phase = DiffPhase::Scanning;
        self.diff.rows.clear();
        self.diff.checked.clear();
        self.diff.error = None;
        self.diff.skip_note = None;
        self.diff.batch_ids.clear();
        self.diff.prep_inflight = false;
        self.busy = true;
        let ctx2 = ctx.clone();
        let ticks = Arc::new(AtomicU64::new(0));
        self.enqueue(handle, ctx, move |session| {
            let tick = {
                let ticks = ticks.clone();
                let ctx2 = ctx2.clone();
                move || {
                    let n = ticks.fetch_add(1, Ordering::Relaxed);
                    if n % 32 == 0 {
                        ctx2.request_repaint();
                    }
                }
            };
            let local = match walk_local_diff(&local_root, &cancel, &scanned, tick) {
                Ok(WalkOutcome::Cancelled) => {
                    return SftpJobResult::DiffScan {
                        gen,
                        outcome: DiffScanOutcome::Cancelled,
                    };
                }
                Ok(WalkOutcome::Done(entries)) => entries,
                Err(e) => {
                    return SftpJobResult::DiffScan {
                        gen,
                        outcome: DiffScanOutcome::Failed(e),
                    };
                }
            };
            // tick was moved; rebuild for the remote walk.
            let tick = {
                let ticks = ticks.clone();
                let ctx2 = ctx2.clone();
                move || {
                    let n = ticks.fetch_add(1, Ordering::Relaxed);
                    if n % 32 == 0 {
                        ctx2.request_repaint();
                    }
                }
            };
            let client = match SftpClient::new(session) {
                Ok(client) => client,
                Err(e) => {
                    return SftpJobResult::DiffScan {
                        gen,
                        outcome: DiffScanOutcome::Failed(e),
                    };
                }
            };
            let remote_resolved = match client.realpath(&remote_root) {
                Ok(path) => Self::normalize_remote_path(path),
                Err(e) => {
                    return SftpJobResult::DiffScan {
                        gen,
                        outcome: DiffScanOutcome::Failed(e),
                    };
                }
            };
            let remote =
                match collect_remote_diff(&client, &remote_resolved, &cancel, &scanned, tick) {
                    Ok(WalkOutcome::Cancelled) => {
                        return SftpJobResult::DiffScan {
                            gen,
                            outcome: DiffScanOutcome::Cancelled,
                        };
                    }
                    Ok(WalkOutcome::Done(entries)) => entries,
                    Err(e) => {
                        return SftpJobResult::DiffScan {
                            gen,
                            outcome: DiffScanOutcome::Failed(e),
                        };
                    }
                };
            let rows = compare_snapshots(&local, &remote);
            SftpJobResult::DiffScan {
                gen,
                outcome: DiffScanOutcome::Done {
                    rows,
                    remote_root: remote_resolved,
                },
            }
        });
        // #242：入队失败时 enqueue 会清空 rx；不可落到 Ready+空行+无 error（会假报「两边一样」）。
        if self.rx.is_none() {
            let lang = crate::i18n::language(ctx);
            let raw = self.pending_status_err.clone().unwrap_or_default();
            let msg = Self::present_diff_channel_or_scan_failure(lang, &raw);
            self.fail_dir_diff_open(msg);
        }
    }

    fn start_dir_sync(
        &mut self,
        handle: &SshSessionHandle,
        ctx: &egui::Context,
        direction: SyncDirection,
        all: bool,
    ) {
        if self.busy || self.rx.is_some() {
            self.pending_status_warn = Some(
                crate::i18n::tr(
                    ctx,
                    "Please wait for the current SFTP operation to finish.",
                    "请等待当前 SFTP 操作完成后再试。",
                )
                .to_string(),
            );
            return;
        }
        if self.diff.phase != DiffPhase::Ready {
            return;
        }
        let plan = if all {
            plan_sync(&self.diff.rows, None, direction)
        } else {
            plan_sync(&self.diff.rows, Some(&self.diff.checked), direction)
        };
        let lang = crate::i18n::language(ctx);
        if !plan.skipped_conflicts.is_empty() {
            let note = format_skip_note(lang, &plan.skipped_conflicts);
            self.diff.skip_note = Some(note.clone());
            self.pending_status_warn = Some(note);
        } else {
            self.diff.skip_note = None;
        }
        if plan.copy.is_empty() && plan.mkdirs.is_empty() {
            if plan.skipped_conflicts.is_empty() {
                self.pending_status_warn = Some(
                    crate::i18n::tr(
                        ctx,
                        "Nothing to sync in this direction.",
                        "这个方向没有需要同步的差异。",
                    )
                    .to_string(),
                );
            }
            return;
        }
        let remote_root = self.diff.remote_root.to_string_lossy().replace('\\', "/");
        let mut copies = Vec::with_capacity(plan.copy.len());
        for item in &plan.copy {
            let Some(local) = join_local(&self.diff.local_root, &item.rel) else {
                self.pending_status_err = Some(format!(
                    "{}: {}",
                    crate::i18n::Locale::from(lang).tr("Sync failed", "同步失败"),
                    item.rel
                ));
                return;
            };
            let Some(remote) = join_remote(&remote_root, &item.rel) else {
                self.pending_status_err = Some(format!(
                    "{}: {}",
                    crate::i18n::Locale::from(lang).tr("Sync failed", "同步失败"),
                    item.rel
                ));
                return;
            };
            copies.push((local, PathBuf::from(remote), item.size, item.rel.clone()));
        }
        let dirs = directory_rels(&plan);
        let upload = matches!(direction, SyncDirection::LocalToRemote);
        self.diff.prep_gen = self.diff.prep_gen.wrapping_add(1);
        let gen = self.diff.prep_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.diff.cancel = Some(cancel.clone());
        self.diff.phase = DiffPhase::Syncing;
        self.diff.prep_inflight = true;
        self.diff.batch_ids.clear();
        self.diff.error = None;
        self.busy = true;
        let local_root = self.diff.local_root.clone();
        let remote_root_path = self.diff.remote_root.clone();
        self.enqueue(handle, ctx, move |session| {
            enum Prep {
                Ok {
                    copies: Vec<(PathBuf, PathBuf, u64, String)>,
                    skipped_existing: Vec<String>,
                },
                Cancelled,
                Failed(String),
            }
            let prep = (|| -> Prep {
                let mut skipped_existing = Vec::new();
                let mut kept = Vec::new();
                if upload {
                    let client = match SftpClient::new(session) {
                        Ok(client) => client,
                        Err(e) => return Prep::Failed(e),
                    };
                    for rel in &dirs {
                        if cancel.load(Ordering::Relaxed) {
                            return Prep::Cancelled;
                        }
                        let Some(remote) = join_remote(&remote_root, rel) else {
                            return Prep::Failed(format!("Invalid path: {rel}"));
                        };
                        if let Err(e) =
                            client.mkdir_p_nofollow(&remote_root_path, Path::new(&remote))
                        {
                            return Prep::Failed(e);
                        }
                    }
                    for (local, remote, size, rel) in copies {
                        if cancel.load(Ordering::Relaxed) {
                            return Prep::Cancelled;
                        }
                        let check = match check_dest_rel(&rel, |prefix| {
                            let path = join_remote(&remote_root, prefix)
                                .ok_or_else(|| format!("Invalid path: {prefix}"))?;
                            Ok(match client.lstat_node(Path::new(&path))? {
                                RemoteNode::Missing => FsNode::Missing,
                                RemoteNode::Dir => FsNode::Dir,
                                RemoteNode::File => FsNode::File,
                                RemoteNode::Symlink => FsNode::Symlink,
                                RemoteNode::Other => FsNode::Other,
                            })
                        }) {
                            Ok(check) => check,
                            Err(e) => return Prep::Failed(e),
                        };
                        match check {
                            DestCheck::Absent => kept.push((local, remote, size, rel)),
                            DestCheck::PresentDir | DestCheck::PresentOther => {
                                skipped_existing.push(rel);
                            }
                            DestCheck::Symlink { at } => {
                                return Prep::Failed(format!("Refusing to follow symlink: {at}"));
                            }
                            DestCheck::Blocked { at } => {
                                return Prep::Failed(format!("Parent is not a directory: {at}"));
                            }
                        }
                    }
                } else {
                    for rel in &dirs {
                        if cancel.load(Ordering::Relaxed) {
                            return Prep::Cancelled;
                        }
                        if let Err(e) = mkdir_local_nofollow(&local_root, rel) {
                            return Prep::Failed(e);
                        }
                    }
                    for (local, remote, size, rel) in copies {
                        if cancel.load(Ordering::Relaxed) {
                            return Prep::Cancelled;
                        }
                        let check = match check_local_rel(&local_root, &rel) {
                            Ok(check) => check,
                            Err(e) => return Prep::Failed(e),
                        };
                        match check {
                            DestCheck::Absent => kept.push((local, remote, size, rel)),
                            DestCheck::PresentDir | DestCheck::PresentOther => {
                                skipped_existing.push(rel);
                            }
                            DestCheck::Symlink { at } => {
                                return Prep::Failed(format!("Refusing to follow symlink: {at}"));
                            }
                            DestCheck::Blocked { at } => {
                                return Prep::Failed(format!("Parent is not a directory: {at}"));
                            }
                        }
                    }
                }
                Prep::Ok {
                    copies: kept,
                    skipped_existing,
                }
            })();
            match prep {
                Prep::Ok {
                    copies,
                    skipped_existing,
                } => SftpJobResult::DiffPrep {
                    gen,
                    outcome: DiffPrepOutcome::Ready {
                        upload,
                        copies,
                        skipped_existing,
                    },
                },
                Prep::Cancelled => SftpJobResult::DiffPrep {
                    gen,
                    outcome: DiffPrepOutcome::Cancelled,
                },
                Prep::Failed(e) => SftpJobResult::DiffPrep {
                    gen,
                    outcome: DiffPrepOutcome::Failed(e),
                },
            }
        });
        // #242：同步预备入队失败同扫描 — 禁止无 error 的空 Ready。
        if self.rx.is_none() {
            let lang = crate::i18n::language(ctx);
            let raw = self.pending_status_err.clone().unwrap_or_default();
            let msg = Self::present_diff_channel_or_sync_failure(lang, &raw);
            self.fail_dir_diff_open(msg);
        }
    }

    fn cancel_dir_diff_activity(&mut self, ctx: &egui::Context) {
        let phase = self.diff.phase;
        let prep = self.diff.prep_inflight;
        self.diff.request_cancel();
        self.xfer.cancel_ids(&self.diff.batch_ids);
        let running = self.diff.batch_ids.iter().any(|id| {
            self.xfer
                .items
                .iter()
                .any(|item| item.id == *id && item.state == XferState::Running)
        });
        if phase == DiffPhase::Syncing && !prep && !running {
            self.pending_status_ok =
                Some(crate::i18n::tr(ctx, "Sync cancelled", "同步已取消").to_string());
            self.settle_dir_sync();
        }
    }

    fn close_dir_diff(&mut self, ctx: &egui::Context) {
        let active = matches!(
            self.diff.phase,
            DiffPhase::Scanning | DiffPhase::Syncing
        );
        self.diff.open = false;
        if active {
            self.cancel_dir_diff_activity(ctx);
        }
    }

    fn present_diff_failure(
        lang: UiLanguage,
        head_en: &'static str,
        head_zh: &'static str,
        err: &str,
    ) -> String {
        format!(
            "{}: {err}",
            crate::i18n::Locale::from(lang).tr(head_en, head_zh)
        )
    }

    /// shell 泵队列满/断开等：技术串对小白无意义，换成人话（#242）。
    fn is_pump_channel_err(err: &str) -> bool {
        err.contains("shell pump queue") || err.contains("SessionJob")
    }

    fn plain_diff_channel_failure(lang: UiLanguage) -> String {
        crate::i18n::Locale::from(lang)
            .tr(
                "Compare couldn't finish — the session or transfer channel dropped. Tap Compare again, or Back to the file list.",
                "对比没做完：会话或传输通道断了。可点「重新对比」再试，或「返回」回文件列表。",
            )
            .to_string()
    }

    fn present_diff_channel_or_scan_failure(lang: UiLanguage, raw: &str) -> String {
        if raw.is_empty() || Self::is_pump_channel_err(raw) {
            Self::plain_diff_channel_failure(lang)
        } else {
            Self::present_diff_failure(lang, "Compare failed", "对比失败", raw)
        }
    }

    fn present_diff_channel_or_sync_failure(lang: UiLanguage, raw: &str) -> String {
        if raw.is_empty() || Self::is_pump_channel_err(raw) {
            crate::i18n::Locale::from(lang)
                .tr(
                    "Sync couldn't start — the session or transfer channel dropped. Tap Compare again, or Back to the file list.",
                    "同步没开始：会话或传输通道断了。可点「重新对比」再试，或「返回」回文件列表。",
                )
                .to_string()
        } else {
            Self::present_diff_failure(lang, "Sync failed", "同步失败", raw)
        }
    }

    /// 对比视图仍打开时：清空结果、写入 error、回到 Ready，避免假报无差异（#242）。
    fn fail_dir_diff_open(&mut self, msg: String) {
        self.diff.rows.clear();
        self.diff.checked.clear();
        self.diff.error = Some(msg.clone());
        self.diff.prep_inflight = false;
        self.diff.cancel = None;
        if self.diff.open {
            self.diff.phase = DiffPhase::Ready;
        } else {
            self.diff.phase = DiffPhase::Idle;
        }
        self.pending_status_err = Some(msg);
    }

    fn settle_dir_sync(&mut self) {
        if self.diff.phase != DiffPhase::Syncing || self.diff.prep_inflight {
            return;
        }
        let alive = self.diff.batch_ids.iter().any(|id| {
            self.xfer.items.iter().any(|item| {
                item.id == *id && matches!(item.state, XferState::Queued | XferState::Running)
            })
        });
        if !alive {
            self.diff.phase = if self.diff.open {
                DiffPhase::Ready
            } else {
                DiffPhase::Idle
            };
            self.diff.batch_ids.clear();
            self.diff.cancel = None;
        }
    }

    fn handle_diff_ui_action(
        &mut self,
        action: DiffUiAction,
        handle: &SshSessionHandle,
        ctx: &egui::Context,
    ) {
        match action {
            DiffUiAction::Close => self.close_dir_diff(ctx),
            DiffUiAction::Rescan => self.start_dir_diff_scan(handle, ctx),
            DiffUiAction::Cancel => self.cancel_dir_diff_activity(ctx),
            DiffUiAction::Sync { direction, all } => {
                self.start_dir_sync(handle, ctx, direction, all)
            }
        }
    }

    /// 双击或「打开」：小文件直接下到临时目录再打开；大文件先问。
    fn request_open_remote_file(
        &mut self,
        handle: &SshSessionHandle,
        entry: &SftpEntry,
        ctx: &egui::Context,
    ) {
        if entry.is_dir {
            return;
        }
        if preview_needs_confirm(entry.size) {
            self.pending_large_open = Some(entry.clone());
            return;
        }
        self.start_remote_edit(handle, entry, ctx);
    }

    fn start_remote_edit(
        &mut self,
        handle: &SshSessionHandle,
        entry: &SftpEntry,
        ctx: &egui::Context,
    ) {
        if self.busy || self.rx.is_some() {
            return;
        }
        if entry.is_dir {
            return;
        }
        let remote = entry.path.clone();
        let local = Self::edit_temp_path(&remote, &entry.name);
        let track_edits = looks_like_text_name(&entry.name);
        self.busy = true;
        self.enqueue(handle, ctx, move |session| {
            let result = (|| -> Result<(PathBuf, u64, u64), String> {
                let client = SftpClient::new(session)?;
                let size = client.remote_size(&remote).unwrap_or(0);
                let mtime = client.remote_mtime(&remote).unwrap_or(0);
                client.download_ex(
                    &remote,
                    &local,
                    WriteMode::Overwrite,
                    None,
                    &mut |_| {},
                    None,
                )?;
                Ok((local, size, mtime))
            })();
            SftpJobResult::EditPrepared {
                remote,
                track_edits,
                result,
            }
        });
    }

    fn request_edit_upload(&mut self, handle: &SshSessionHandle, ctx: &egui::Context) {
        let Some(session) = self.remote_edit.clone() else {
            return;
        };
        if self.busy || self.rx.is_some() {
            return;
        }
        self.busy = true;
        let remote = session.remote.clone();
        let local = session.local.clone();
        let session_size = session.remote_size;
        let session_mtime = session.remote_mtime;
        self.enqueue(handle, ctx, move |session| {
            let result = (|| -> Result<(u64, u64), String> {
                let client = SftpClient::new(session)?;
                let size = client.remote_size(&remote).unwrap_or(0);
                let mtime = client.remote_mtime(&remote).unwrap_or(0);
                Ok((size, mtime))
            })();
            SftpJobResult::EditConflictCheck {
                remote,
                local,
                session_size,
                session_mtime,
                result,
            }
        });
    }

    fn spawn_chmod(
        &mut self,
        handle: &SshSessionHandle,
        paths: Vec<PathBuf>,
        mode: u32,
        recursive: bool,
        ctx: &egui::Context,
    ) {
        if self.busy || paths.is_empty() {
            return;
        }
        self.busy = true;
        let cancel = Arc::new(AtomicBool::new(false));
        let lang = crate::i18n::language(ctx);
        self.enqueue(handle, ctx, move |session| {
            let msg = (|| -> Result<String, String> {
                let client = SftpClient::new(session)?;
                let mut n = 0usize;
                for p in &paths {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    if recursive {
                        n += client.chmod_recursive(p, mode, Some(&cancel))?;
                    } else {
                        client.chmod(p, mode)?;
                        n += 1;
                    }
                }
                Ok(match lang {
                    UiLanguage::En => format!("Updated permissions on {n} item(s)"),
                    UiLanguage::Zh => format!("已更新 {n} 项权限"),
                })
            })();
            SftpJobResult::ChmodDone(msg)
        });
    }

    fn spawn_remove_many(
        &mut self,
        handle: &SshSessionHandle,
        paths: Vec<PathBuf>,
        ctx: &egui::Context,
    ) {
        if self.busy || paths.is_empty() {
            return;
        }
        self.busy = true;
        self.pending_audit = Some(("sftp.delete", format!("{} items", paths.len())));
        let lang = crate::i18n::language(ctx);
        self.enqueue(handle, ctx, move |session| {
            let msg = (|| -> Result<String, String> {
                let client = SftpClient::new(session)?;
                let mut n = 0usize;
                for p in &paths {
                    client.remove(p)?;
                    n += 1;
                }
                Ok(match lang {
                    UiLanguage::En => format!("Deleted {n} remote item(s)"),
                    UiLanguage::Zh => format!("已删除 {n} 个远端项"),
                })
            })();
            SftpJobResult::RemoveMany(msg)
        });
    }

    fn paint_bookmark_row(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        side_local: bool,
        current_path: PathBuf,
        navigate: &mut Option<PathBuf>,
    ) {
        let hit = theme.size_panel_header_control_h();
        let is_bookmarked = if side_local {
            self.bookmarks
                .local
                .iter()
                .any(|p| PathBuf::from(p) == current_path)
        } else {
            self.bookmarks
                .remote_bookmarks(&self.host_key)
                .iter()
                .any(|p| PathBuf::from(p) == current_path)
        };
        let star = if is_bookmarked { "★" } else { "☆" };
        let tip = crate::i18n::tr(ctx, "Bookmark this path", "收藏此路径");
        let star_label = crate::i18n::tr(ctx, "Save", "收藏");
        let star_color = if is_bookmarked {
            theme.accent_color()
        } else {
            theme.text_secondary()
        };
        let star_font = egui::FontId::proportional(theme.font_size_caption());
        let star_galley = ui.ctx().fonts_mut(|f| f.layout_no_wrap(star_label.to_string(), star_font, star_color));
        let star_w = hit + 2.0 + star_galley.size().x + 4.0;
        let (star_rect, star_resp) =
            ui.allocate_exact_size(egui::vec2(star_w, hit), egui::Sense::click());
        if star_resp.hovered() {
            ui.painter().rect_filled(
                star_rect,
                theme.radius_list_item(),
                theme.color_tab_bar_icon_btn_hover_fill(),
            );
        }
        ui.painter().text(
            egui::pos2(star_rect.left() + hit * 0.5, star_rect.center().y),
            egui::Align2::CENTER_CENTER,
            star,
            egui::FontId::proportional(theme.font_size_body()),
            star_color,
        );
        ui.painter().galley(
            egui::pos2(
                star_rect.left() + hit + 2.0,
                star_rect.center().y - star_galley.size().y * 0.5,
            ),
            star_galley,
            star_color,
        );
        if star_resp.on_hover_text(tip).clicked() {
            if side_local {
                if is_bookmarked {
                    self.bookmarks
                        .remove_local_bookmark(&current_path.to_string_lossy());
                } else {
                    self.bookmarks.add_local_bookmark(&current_path);
                }
            } else if is_bookmarked {
                self.bookmarks.remove_remote_bookmark(
                    &self.host_key,
                    &current_path.to_string_lossy(),
                );
            } else {
                self.bookmarks
                    .add_remote_bookmark(&self.host_key, &current_path);
            }
        }
        let jump_lbl = crate::i18n::tr(ctx, "Go to", "前往");
        let jump_tip = crate::i18n::tr(
            ctx,
            "Open a bookmarked or recent folder",
            "打开收藏或最近去过的目录",
        );
        let path_font = egui::FontId::proportional(theme.font_size_caption());
        let path_galley = ui.ctx().fonts_mut(|f| {
            f.layout_no_wrap(jump_lbl.to_string(), path_font, theme.text_secondary())
        });
        let chevron = 8.0;
        let path_w = path_galley.size().x + 6.0 + chevron + 8.0;
        let (path_rect, path_resp) =
            ui.allocate_exact_size(egui::vec2(path_w, hit), egui::Sense::click());
        if path_resp.hovered() {
            ui.painter().rect_filled(
                path_rect,
                theme.radius_list_item(),
                theme.color_tab_bar_icon_btn_hover_fill(),
            );
        }
        let text_x = path_rect.left() + 4.0;
        ui.painter().galley(
            egui::pos2(text_x, path_rect.center().y - path_galley.size().y * 0.5),
            path_galley.clone(),
            theme.text_primary(),
        );
        let tip = egui::pos2(text_x + path_galley.size().x + 6.0 + chevron * 0.5, path_rect.center().y + 1.0);
        let stroke = egui::Stroke::new(1.4, theme.text_secondary());
        ui.painter().line_segment(
            [tip + egui::vec2(-chevron * 0.45, -2.0), tip],
            stroke,
        );
        ui.painter().line_segment(
            [tip + egui::vec2(chevron * 0.45, -2.0), tip],
            stroke,
        );
        let popup_id = ui.make_persistent_id(if side_local {
            "sftp_local_paths"
        } else {
            "sftp_remote_paths"
        });
        let just_toggled = path_resp.on_hover_text(jump_tip).clicked();
        if just_toggled {
            egui::Popup::toggle_id(ui.ctx(), popup_id);
        }
        if egui::Popup::is_id_open(ui.ctx(), popup_id) {
            let tidy = |items: Vec<String>| -> Vec<String> {
                let mut out = Vec::new();
                let mut seen = std::collections::HashSet::new();
                for raw in items {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() || trimmed == "." {
                        continue;
                    }
                    let key = if side_local {
                        trimmed.to_string()
                    } else {
                        Self::normalize_remote_path(PathBuf::from(trimmed))
                            .to_string_lossy()
                            .into_owned()
                    };
                    if key.is_empty() || key == "." || !seen.insert(key.clone()) {
                        continue;
                    }
                    out.push(key);
                }
                out
            };
            let bookmarks: Vec<String> = tidy(if side_local {
                self.bookmarks.local.clone()
            } else {
                self.bookmarks.remote_bookmarks(&self.host_key).to_vec()
            });
            let recent: Vec<String> = tidy(if side_local {
                self.bookmarks.recent_local.clone()
            } else {
                self.bookmarks.recent_remote(&self.host_key).to_vec()
            });
            let fav = crate::i18n::tr(ctx, "Bookmarks", "收藏").to_string();
            let recent_title = crate::i18n::tr(ctx, "Recent", "最近").to_string();
            let empty_hint = crate::i18n::tr(
                ctx,
                "No saved folders yet. Use the star to bookmark this one.",
                "还没有可前往的目录，点旁边的星可以记下当前目录",
            )
            .to_string();
            let row_label = |p: &str| -> String {
                let n = p.chars().count();
                if n <= 36 {
                    p.to_string()
                } else {
                    let head: String = p.chars().take(16).collect();
                    let tail: String = p.chars().skip(n - 16).collect();
                    format!("{head}…{tail}")
                }
            };
            let widest = ui.ctx().fonts_mut(|mut f| {
                let measure = |f: &mut egui::epaint::text::FontsView<'_>, text: &str, size: f32| {
                    f.layout_no_wrap(
                        text.to_string(),
                        egui::FontId::proportional(size),
                        egui::Color32::WHITE,
                    )
                    .size()
                    .x
                };
                let mut w = if bookmarks.is_empty() && recent.is_empty() {
                    measure(&mut f, &empty_hint, theme.font_size_caption())
                } else {
                    0.0
                };
                if !bookmarks.is_empty() {
                    w = w.max(measure(&mut f, &fav, theme.font_size_small()));
                }
                if !recent.is_empty() {
                    w = w.max(measure(&mut f, &recent_title, theme.font_size_small()));
                }
                for p in bookmarks.iter().chain(recent.iter()) {
                    w = w.max(measure(&mut f, &row_label(p), theme.font_size_body()));
                }
                w
            });
            let popup_w = (widest + 36.0).clamp(path_rect.width(), 320.0);
            let screen = ui.ctx().content_rect();
            let mut pos = egui::pos2(path_rect.left(), path_rect.bottom() + 2.0);
            if pos.x + popup_w > screen.right() - 8.0 {
                pos.x = (screen.right() - 8.0 - popup_w).max(screen.left() + 8.0);
            }
            let area = egui::Area::new(popup_id)
                .order(egui::Order::Foreground)
                .fixed_pos(pos)
                .constrain(false)
                .show(ui.ctx(), |ui| {
                    ui.set_width(popup_w);
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        crate::ui::chrome::apply_context_menu_style(ui, theme);
                        ui.set_max_width(popup_w - 16.0);
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        if bookmarks.is_empty() && recent.is_empty() {
                            ui.label(
                                egui::RichText::new(&empty_hint)
                                    .size(theme.font_size_caption())
                                    .color(theme.text_tertiary()),
                            );
                        }
                        let mut paint_section = |ui: &mut egui::Ui, title: &str, items: &[String]| {
                            if items.is_empty() {
                                return;
                            }
                            ui.label(
                                egui::RichText::new(title)
                                    .size(theme.font_size_small())
                                    .color(theme.text_tertiary()),
                            );
                            for p in items {
                                let shown = row_label(p);
                                if ui.selectable_label(false, shown).on_hover_text(p).clicked() {
                                    *navigate = Some(PathBuf::from(p));
                                    egui::Popup::close_id(ui.ctx(), popup_id);
                                }
                            }
                        };
                        paint_section(ui, &fav, &bookmarks);
                        if !bookmarks.is_empty() && !recent.is_empty() {
                            ui.separator();
                        }
                        paint_section(ui, &recent_title, &recent);
                    });
                });
            if !just_toggled && area.response.clicked_elsewhere() {
                egui::Popup::close_id(ui.ctx(), popup_id);
            }
        }
    }

    fn remote_basename_exists(&self, name: &str) -> bool {
        self.entries.iter().any(|e| e.name == name)
    }

    fn remote_entry_size(&self, name: &str) -> u64 {
        self.entries
            .iter()
            .find(|e| e.name == name)
            .map(|e| e.size)
            .unwrap_or(0)
    }

    fn enqueue_xfer(
        &mut self,
        handle: &SshSessionHandle,
        kind: XferKind,
        local: PathBuf,
        remote: PathBuf,
        mode: WriteMode,
        ctx: &egui::Context,
    ) {
        let total_hint = match kind {
            XferKind::Upload => std::fs::metadata(&local).map(|m| m.len()).unwrap_or(0),
            XferKind::Download => self
                .entries
                .iter()
                .find(|e| e.path == remote)
                .map(|e| e.size)
                .unwrap_or(0),
        };
        self.xfer.push(kind, local, remote, mode, total_hint);
        self.kick_xfer_queue(handle, ctx);
    }

    /// 上传：按覆盖策略决定询问 / 覆盖 / 跳过 / 续传。
    fn request_upload(
        &mut self,
        handle: &SshSessionHandle,
        remote: PathBuf,
        local: PathBuf,
        ctx: &egui::Context,
    ) {
        let name = remote
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let source_size = std::fs::metadata(&local).map(|m| m.len()).unwrap_or(0);
        let dest_exists = !name.is_empty() && self.remote_basename_exists(&name);
        let dest_size = if dest_exists {
            self.remote_entry_size(&name)
        } else {
            0
        };
        self.resolve_and_enqueue_upload(handle, remote, local, source_size, dest_exists, dest_size, ctx);
    }

    fn resolve_and_enqueue_upload(
        &mut self,
        handle: &SshSessionHandle,
        remote: PathBuf,
        local: PathBuf,
        source_size: u64,
        dest_exists: bool,
        dest_size: u64,
        ctx: &egui::Context,
    ) {
        if !dest_exists || dest_size == 0 {
            self.enqueue_xfer(handle, XferKind::Upload, local, remote, WriteMode::Overwrite, ctx);
            return;
        }
        match self.xfer.policy {
            OverwritePolicy::Ask => {
                self.pending_overwrite = Some(PendingOverwrite::Upload {
                    remote,
                    local,
                    source_size,
                    dest_size,
                });
            }
            OverwritePolicy::OverwriteAll => {
                self.enqueue_xfer(handle, XferKind::Upload, local, remote, WriteMode::Overwrite, ctx);
            }
            OverwritePolicy::SkipAll => {
                self.pending_status_ok = Some(
                    crate::i18n::tr(ctx, "Skipped existing file", "已跳过同名文件").to_string(),
                );
            }
            OverwritePolicy::ResumeAll => {
                if dest_size < source_size {
                    self.enqueue_xfer(handle, XferKind::Upload, local, remote, WriteMode::Resume, ctx);
                } else if dest_size == source_size {
                    self.pending_status_ok = Some(
                        crate::i18n::tr(ctx, "Already complete — skipped", "已完整，已跳过")
                            .to_string(),
                    );
                } else {
                    self.enqueue_xfer(handle, XferKind::Upload, local, remote, WriteMode::Overwrite, ctx);
                }
            }
            OverwritePolicy::IfNewerAll => {
                let src_m = std::fs::metadata(&local)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs());
                let entry = remote
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|name| self.entries.iter().find(|e| e.name == name));
                let dst_m = entry.map(|e| e.modified.timestamp().max(0) as u64);
                match resolve_write_mode_mtime(
                    OverwritePolicy::IfNewerAll,
                    dest_exists,
                    dest_size,
                    source_size,
                    src_m,
                    dst_m,
                ) {
                    Some(mode) => {
                        self.enqueue_xfer(handle, XferKind::Upload, local, remote, mode, ctx);
                    }
                    None => {
                        self.pending_status_ok = Some(
                            crate::i18n::tr(ctx, "Already up to date — skipped", "已是最新，已跳过")
                                .to_string(),
                        );
                    }
                }
            }
        }
    }

    /// 下载：按覆盖策略决定询问 / 覆盖 / 跳过 / 续传。
    fn request_download(
        &mut self,
        handle: &SshSessionHandle,
        remote: PathBuf,
        local: PathBuf,
        ctx: &egui::Context,
    ) {
        let source_size = self
            .entries
            .iter()
            .find(|e| e.path == remote)
            .map(|e| e.size)
            .unwrap_or(0);
        let dest_exists = local.exists();
        let dest_size = if dest_exists {
            std::fs::metadata(&local).map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        self.resolve_and_enqueue_download(
            handle,
            remote,
            local,
            source_size,
            dest_exists,
            dest_size,
            ctx,
        );
    }

    fn resolve_and_enqueue_download(
        &mut self,
        handle: &SshSessionHandle,
        remote: PathBuf,
        local: PathBuf,
        source_size: u64,
        dest_exists: bool,
        dest_size: u64,
        ctx: &egui::Context,
    ) {
        if !dest_exists || dest_size == 0 {
            self.enqueue_xfer(handle, XferKind::Download, local, remote, WriteMode::Overwrite, ctx);
            return;
        }
        match self.xfer.policy {
            OverwritePolicy::Ask => {
                self.pending_overwrite = Some(PendingOverwrite::Download {
                    remote,
                    local,
                    source_size,
                    dest_size,
                });
            }
            OverwritePolicy::OverwriteAll => {
                self.enqueue_xfer(handle, XferKind::Download, local, remote, WriteMode::Overwrite, ctx);
            }
            OverwritePolicy::SkipAll => {
                self.pending_status_ok = Some(
                    crate::i18n::tr(ctx, "Skipped existing file", "已跳过同名文件").to_string(),
                );
            }
            OverwritePolicy::ResumeAll => {
                if dest_size < source_size {
                    self.enqueue_xfer(handle, XferKind::Download, local, remote, WriteMode::Resume, ctx);
                } else if dest_size == source_size {
                    self.pending_status_ok = Some(
                        crate::i18n::tr(ctx, "Already complete — skipped", "已完整，已跳过")
                            .to_string(),
                    );
                } else {
                    self.enqueue_xfer(handle, XferKind::Download, local, remote, WriteMode::Overwrite, ctx);
                }
            }
            OverwritePolicy::IfNewerAll => {
                let src_m = self
                    .entries
                    .iter()
                    .find(|e| e.path == remote)
                    .map(|e| e.modified.timestamp().max(0) as u64);
                let dst_m = std::fs::metadata(&local)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs());
                match resolve_write_mode_mtime(
                    OverwritePolicy::IfNewerAll,
                    dest_exists,
                    dest_size,
                    source_size,
                    src_m,
                    dst_m,
                ) {
                    Some(mode) => {
                        self.enqueue_xfer(handle, XferKind::Download, local, remote, mode, ctx);
                    }
                    None => {
                        self.pending_status_ok = Some(
                            crate::i18n::tr(ctx, "Already up to date — skipped", "已是最新，已跳过")
                                .to_string(),
                        );
                    }
                }
            }
        }
    }

    fn request_upload_many(
        &mut self,
        handle: &SshSessionHandle,
        cwd: PathBuf,
        locals: Vec<PathBuf>,
        ctx: &egui::Context,
    ) {
        let mut conflict_names = Vec::new();
        for local in &locals {
            if let Some(name) = local.file_name().and_then(|n| n.to_str()) {
                if self.remote_basename_exists(name) {
                    conflict_names.push(name.to_string());
                }
            }
        }
        if !conflict_names.is_empty() && self.xfer.policy == OverwritePolicy::Ask {
            self.pending_overwrite = Some(PendingOverwrite::UploadMany {
                cwd,
                locals,
                conflict_names,
            });
            return;
        }
        for local in locals {
            let fname = local
                .file_name()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("upload.bin"));
            let remote = cwd.join(&fname);
            let name = fname.to_string_lossy().into_owned();
            let source_size = std::fs::metadata(&local).map(|m| m.len()).unwrap_or(0);
            let src_m = std::fs::metadata(&local)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            let dest_exists = self.remote_basename_exists(&name);
            let dest_size = self.remote_entry_size(&name);
            let dst_m = self
                .entries
                .iter()
                .find(|e| e.name == name)
                .map(|e| e.modified.timestamp().max(0) as u64);
            match resolve_write_mode_mtime(
                self.xfer.policy,
                dest_exists,
                dest_size,
                source_size,
                src_m,
                dst_m,
            ) {
                Some(mode) => self.enqueue_xfer(handle, XferKind::Upload, local, remote, mode, ctx),
                None if self.xfer.policy == OverwritePolicy::SkipAll
                    || (dest_exists && dest_size == source_size) => {}
                None => self.enqueue_xfer(
                    handle,
                    XferKind::Upload,
                    local,
                    remote,
                    WriteMode::Overwrite,
                    ctx,
                ),
            }
        }
    }

    fn confirm_overwrite_with_mode(
        &mut self,
        handle: &SshSessionHandle,
        ctx: &egui::Context,
        mode: WriteMode,
        set_policy: Option<OverwritePolicy>,
    ) {
        if let Some(p) = set_policy {
            self.xfer.policy = p;
        }
        match self.pending_overwrite.take() {
            Some(PendingOverwrite::Upload { remote, local, .. }) => {
                self.enqueue_xfer(handle, XferKind::Upload, local, remote, mode, ctx);
            }
            Some(PendingOverwrite::Download { remote, local, .. }) => {
                self.enqueue_xfer(handle, XferKind::Download, local, remote, mode, ctx);
            }
            Some(PendingOverwrite::UploadMany { cwd, locals, .. }) => {
                for local in locals {
                    let fname = local
                        .file_name()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from("upload.bin"));
                    let remote = cwd.join(&fname);
                    self.enqueue_xfer(handle, XferKind::Upload, local, remote, mode, ctx);
                }
            }
            None => {}
        }
    }

    fn skip_pending_overwrite(
        &mut self,
        handle: &SshSessionHandle,
        ctx: &egui::Context,
        set_policy: Option<OverwritePolicy>,
    ) {
        if let Some(p) = set_policy {
            self.xfer.policy = p;
        }
        // UploadMany：跳过冲突项，仍上传无冲突文件。
        if let Some(PendingOverwrite::UploadMany { cwd, locals, conflict_names }) =
            self.pending_overwrite.take()
        {
            let conflict: std::collections::HashSet<&str> =
                conflict_names.iter().map(|s| s.as_str()).collect();
            for local in locals {
                let name = local
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_string();
                if conflict.contains(name.as_str()) {
                    continue;
                }
                let remote = cwd.join(&name);
                self.enqueue_xfer(handle, XferKind::Upload, local, remote, WriteMode::Overwrite, ctx);
            }
        } else {
            self.pending_overwrite = None;
        }
        self.pending_status_ok = Some(
            crate::i18n::tr(ctx, "Skipped existing file", "已跳过同名文件").to_string(),
        );
    }

    fn begin_rename_selected(&mut self) {
        let Some(path) = self.remote_selected.primary().cloned() else {
            return;
        };
        if self.remote_selected.len() != 1 {
            return;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if name.is_empty() || name == "." || name == ".." {
            return;
        }
        self.rename_from = Some(path);
        self.rename_name = name;
        self.show_rename_dialog = true;
    }

    /// 本机文件行右键：打开 / 在文件管理器中显示，以及传输相关项。
    fn local_entry_context_menu(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        handle: &SshSessionHandle,
        entry: &LocalEntry,
    ) {
        crate::ui::chrome::apply_context_menu_style(ui, theme);
        if entry.is_dir {
            let lbl = crate::i18n::tr(ctx, "Show in folder", "在文件管理器中显示");
            if crate::ui::chrome::popup_menu_button(ui, theme, lbl).clicked() {
                if !crate::platform::reveal_directory(&entry.path) {
                    self.pending_status_err = Some(
                        crate::i18n::tr(
                            ctx,
                            "Could not open folder in file manager",
                            "无法在文件管理器中打开该目录",
                        )
                        .to_string(),
                    );
                }
            }
        } else {
            let lbl = crate::i18n::tr(ctx, "Open", "打开");
            if crate::ui::chrome::popup_menu_button(ui, theme, lbl).clicked() {
                if let Err(e) = crate::platform::open_file(&entry.path) {
                    let lang = crate::i18n::language(ctx);
                    self.pending_status_err = Some(crate::i18n::localize_backend_error(lang, &e));
                }
            }
        }
        self.xfer_context_menu(ui, theme, ctx, handle);
    }

    fn remote_row_context_menu(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        handle: &SshSessionHandle,
        entry: &crate::ssh::SftpEntry,
    ) {
        crate::ui::chrome::apply_context_menu_style(ui, theme);
        if !self.remote_selected.contains(&entry.path) {
            self.remote_selected.set_only(entry.path.clone());
        }
        if entry.is_dir {
            let lbl = crate::i18n::tr(ctx, "Open in this terminal", "在当前终端打开");
            if crate::ui::chrome::popup_menu_button(ui, theme, lbl).clicked() {
                self.queue_terminal_cd(&entry.path);
                return;
            }
        }
        self.xfer_context_menu(ui, theme, ctx, handle);
    }

    /// 上传 / 下载 / 删除远端 — 文件列表右键菜单(点行或空白均可用)。
    fn xfer_context_menu(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        handle: &SshSessionHandle,
    ) {
        crate::ui::chrome::apply_context_menu_style(ui, theme);
        let upload = self.local_upload_job();
        let download = self.remote_download_job();
        let delete_paths: Vec<PathBuf> = self.remote_selected.paths_vec();
        let open_entry = self.remote_selected.primary().and_then(|p| {
            self.entries
                .iter()
                .find(|e| &e.path == p && !e.is_dir)
                .cloned()
        });
        let upload_lbl = crate::i18n::tr(ctx, "Upload", "上传");
        let download_lbl = crate::i18n::tr(ctx, "Download", "下载");
        let delete_lbl = crate::i18n::tr(ctx, "Delete remote", "删除远端");
        if !self.local_selected.is_empty() {
            if crate::ui::chrome::popup_menu_button(ui, theme, upload_lbl).clicked() {
                self.upload_selected_local(handle, ctx);
            }
        } else if let Some((remote, local)) = upload {
            if crate::ui::chrome::popup_menu_button(ui, theme, upload_lbl).clicked() {
                self.request_upload(handle, remote, local, ctx);
            }
        }
        if !self.remote_selected.is_empty() {
            if crate::ui::chrome::popup_menu_button(ui, theme, download_lbl).clicked() {
                self.download_selected_remote(handle, ctx);
            }
        } else if let Some((remote, local)) = download {
            if crate::ui::chrome::popup_menu_button(ui, theme, download_lbl).clicked() {
                self.request_download(handle, remote, local, ctx);
            }
        }
        if let Some(entry) = open_entry {
            let edit_lbl = if looks_like_text_name(&entry.name) {
                crate::i18n::tr(ctx, "Quick edit", "快速编辑")
            } else {
                crate::i18n::tr(ctx, "Open", "打开")
            };
            if crate::ui::chrome::popup_menu_button(ui, theme, edit_lbl).clicked() {
                self.request_open_remote_file(handle, &entry, ctx);
            }
        }
        let rename_lbl = crate::i18n::tr(ctx, "Rename", "重命名");
        if self.remote_selected.len() == 1
            && crate::ui::chrome::popup_menu_button(ui, theme, rename_lbl).clicked()
        {
            self.begin_rename_selected();
        }
        let chmod_lbl = crate::i18n::tr(ctx, "Permissions…", "权限…");
        if !delete_paths.is_empty()
            && crate::ui::chrome::popup_menu_button(ui, theme, chmod_lbl).clicked()
        {
            if let Some(p) = self.remote_selected.primary() {
                if let Some(entry) = self.entries.iter().find(|e| &e.path == p) {
                    self.chmod_octal = Self::permissions_display_to_octal(&entry.permissions)
                        .unwrap_or_else(|| "644".into());
                }
            }
            self.chmod_recursive = false;
            self.pending_chmod_recursive_confirm = false;
            self.show_chmod_dialog = true;
        }
        if !delete_paths.is_empty() {
            if crate::ui::chrome::popup_menu_button(ui, theme, delete_lbl).clicked() {
                self.pending_delete = if delete_paths.len() == 1 {
                    Some(PendingDeletePrompt::One(delete_paths[0].clone()))
                } else {
                    Some(PendingDeletePrompt::Many(delete_paths))
                };
            }
        }
    }

    /// 列表空白区右键(传输菜单)。
    fn paint_list_blank_context(
        ui: &mut egui::Ui,
        width: f32,
        add_menu: impl FnOnce(&mut egui::Ui),
    ) {
        let h = ui.available_height();
        if h < 2.0 {
            return;
        }
        let (_, response) = ui.allocate_exact_size(
            egui::vec2(width.max(1.0), h),
            Sense::click(),
        );
        response.context_menu(add_menu);
    }

    /// 本机分区 chrome(标题/路径/操作/表头，不含列表滚动区)。
    fn estimate_local_section_chrome(theme: &Theme) -> f32 {
        let band_h = theme.size_sftp_toolbar_row_h();
        let caption = theme.font_size_caption() + theme.spacing_xs();
        theme.spacing_body_pad() * 2.0
            + caption
            + band_h
            + theme.spacing_xs()
            + theme.size_panel_header_control_h()
            + theme.size_file_list_row_h()
    }

    /// 远端分区 chrome。
    fn estimate_remote_section_chrome(theme: &Theme) -> f32 {
        Self::estimate_local_section_chrome(theme)
    }

    fn quiet_icon(
        ui: &mut egui::Ui,
        theme: &Theme,
        icon: crate::ui::icons::IconId,
        tip: &str,
        enabled: bool,
    ) -> bool {
        let color = if enabled {
            theme.text_primary()
        } else {
            theme.text_tertiary()
        };
        let resp = crate::ui::chrome::icon_button(ui, theme, icon, color).on_hover_text(tip);
        enabled && resp.clicked()
    }

    /// #441：单个带标签动作按钮的像素宽（按当前字体实量，不写死中文）。
    fn flux_action_width(ui: &egui::Ui, theme: &Theme, label: &str) -> f32 {
        let hit = theme.size_panel_header_control_h();
        let font = egui::FontId::proportional(theme.font_size_caption());
        let galley = ui.ctx().fonts_mut(|f| {
            f.layout_no_wrap(label.to_string(), font, theme.text_primary())
        });
        hit + 2.0 + galley.size().x + 4.0
    }

    /// #441：图标-only 只作为「面板窄到连单个带标签按钮都放不下」的降级。
    /// 默认宽度走换行（见 [`flux_tool_row`]），标签始终完整可见，不写死语言、不拿 tip 量宽。
    fn flux_row_compact(ui: &egui::Ui, theme: &Theme, labels: &[&str]) -> bool {
        let widest = labels
            .iter()
            .map(|l| Self::flux_action_width(ui, theme, l))
            .fold(0.0_f32, f32::max);
        Self::flux_compact_from_widths(ui.max_rect().width(), widest)
    }

    /// 纯判定：可用宽 `w` 容纳不下最宽的单个带标签按钮时才降级图标-only。
    fn flux_compact_from_widths(w: f32, widest_labeled_btn: f32) -> bool {
        w < widest_labeled_btn + 8.0
    }

    /// #441：compact=true 时只画图标（hover 保留全称），防止窄面板下按钮被裁。
    fn flux_action_compact(
        ui: &mut egui::Ui,
        theme: &Theme,
        icon: crate::ui::icons::IconId,
        label: &str,
        tip: &str,
        enabled: bool,
        compact: bool,
    ) -> bool {
        let hit = theme.size_panel_header_control_h();
        let color = if enabled {
            theme.text_primary()
        } else {
            theme.text_tertiary()
        };
        let font = egui::FontId::proportional(theme.font_size_caption());
        let galley =
            ui.ctx().fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), color));
        let gap = 2.0;
        let w = if compact {
            hit + 4.0
        } else {
            hit + gap + galley.size().x + 4.0
        };
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, hit), egui::Sense::click());
        if resp.hovered() && enabled {
            ui.painter().rect_filled(
                rect,
                theme.radius_list_item(),
                theme.color_tab_bar_icon_btn_hover_fill(),
            );
        }
        let icon_rect = egui::Rect::from_min_size(rect.min, egui::vec2(hit, hit));
        crate::ui::icons::paint_icon(
            ui,
            icon_rect,
            icon,
            color,
            (hit - 2.0).min(theme.size_icon_glyph()),
        );
        if !compact {
            ui.painter().galley(
                egui::pos2(
                    icon_rect.right() + gap,
                    rect.center().y - galley.size().y * 0.5,
                ),
                galley,
                color,
            );
        }
        enabled && resp.on_hover_text(tip).clicked()
    }

    fn paint_selection_chip(ui: &mut egui::Ui, theme: &Theme, ctx: &egui::Context, n: usize) {
        if n == 0 {
            return;
        }
        ui.label(
            egui::RichText::new(format!(
                "{} {n}",
                crate::i18n::tr(ctx, "Selected", "已选")
            ))
            .size(theme.font_size_small())
            .color(theme.accent_color()),
        );
    }

    /// 在本机/远端分区绘制前，一次性拆分两侧文件列表可用高度(各约一半)。
    fn split_file_list_heights(ui: &egui::Ui, theme: &Theme) -> (f32, f32) {
        let row_h = theme.size_file_list_row_h();
        let min_list = row_h * 2.5;
        let local_chrome = Self::estimate_local_section_chrome(theme);
        let remote_chrome = Self::estimate_remote_section_chrome(theme);
        let gap = theme.spacing_sm() * 2.0;
        let slack = theme.spacing_lg() + row_h;
        let total = ui.available_height();
        let list_total =
            (total - local_chrome - remote_chrome - gap - slack).max(min_list * 2.0);
        let half = list_total * 0.5;
        (half.max(min_list), (list_total - half).max(min_list))
    }

    pub fn new() -> Self {
        let local_root = crate::core::local_dir::current().dir;
        Self {
            last_local_by_host: std::collections::HashMap::new(),
            pending_status_warn: None,
            last_local_generation: crate::core::local_dir::generation(),
            cwd: PathBuf::from("."),
            entries: Vec::new(),
            path_edit: ".".to_string(),
            remote_selected: SelectionSet::default(),
            local_cwd: local_root.clone(),
            local_entries: Vec::new(),
            local_path_edit: Self::local_path_display(&local_root),
            local_selected: SelectionSet::default(),
            local_filter: String::new(),
            remote_filter: String::new(),
            bookmarks: SftpBookmarkStore::load(),
            host_key: String::new(),
            remote_edit: None,
            edit_dirty: false,
            pending_edit_upload: None,
            pending_edit_conflict: None,
            show_chmod_dialog: false,
            chmod_octal: "644".to_string(),
            chmod_recursive: false,
            pending_chmod_recursive_confirm: false,
            tree_cancel: None,
            tree_busy: false,
            deferred_upload_files: Vec::new(),
            deferred_download_files: Vec::new(),
            local_list_err: None,
            list_err: None,
            pending_status_ok: None,
            pending_status_err: None,
            busy: false,
            rx: None,
            xfer_progress_rx: None,
            xfer: XferQueue::new(),
            mkdir_name: String::new(),
            show_mkdir_dialog: false,
            pending_delete: None,
            pending_large_open: None,
            pending_overwrite: None,
            show_rename_dialog: false,
            rename_from: None,
            rename_name: String::new(),
            pending_refresh_after_op: false,
            pending_auto_list: false,
            pending_audit: None,
            deferred_gui_download: None,
            last_panel_slot_rect: None,
            local_sort: FileSortState::default(),
            remote_sort: FileSortState::default(),
            local_path_editing: false,
            remote_path_editing: false,
            pending_ssh_cta: None,
            pending_terminal_cmd: None,
            flux_details_open: false,
            diff: DirDiffUi::default(),
        }
    }

    pub fn request_list_on_open(&mut self) {
        self.pending_auto_list = true;
    }

    /// display-link 跳转（#90）：预置远端目录，配合 `request_list_on_open` 首次加载直达。
    pub fn jump_to_remote_dir(&mut self, dir: PathBuf) {
        self.cwd = Self::normalize_remote_path(dir);
        self.path_edit = self.cwd.to_string_lossy().into_owned();
    }

    #[inline]
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn reset(&mut self) {
        self.cwd = PathBuf::from(".");
        self.entries.clear();
        self.path_edit = ".".to_string();
        self.remote_selected.clear();
        let local_root = crate::core::local_dir::current().dir;
        self.local_cwd = local_root.clone();
        self.local_entries.clear();
        self.local_path_edit = Self::local_path_display(&local_root);
        self.local_selected.clear();
        self.local_filter.clear();
        self.remote_filter.clear();
        self.remote_edit = None;
        self.edit_dirty = false;
        self.pending_edit_upload = None;
        self.pending_edit_conflict = None;
        self.show_chmod_dialog = false;
        self.chmod_recursive = false;
        self.pending_chmod_recursive_confirm = false;
        self.tree_cancel = None;
        self.tree_busy = false;
        self.deferred_upload_files.clear();
        self.deferred_download_files.clear();
        self.local_list_err = None;
        self.list_err = None;
        self.pending_status_ok = None;
        self.pending_status_err = None;
        self.busy = false;
        self.rx = None;
        self.xfer_progress_rx = None;
        self.xfer.clear();
        self.mkdir_name.clear();
        self.show_mkdir_dialog = false;
        self.pending_delete = None;
        self.pending_overwrite = None;
        self.show_rename_dialog = false;
        self.rename_from = None;
        self.rename_name.clear();
        self.pending_large_open = None;
        self.pending_refresh_after_op = false;
        self.pending_auto_list = false;
        self.pending_audit = None;
        self.deferred_gui_download = None;
        self.last_panel_slot_rect = None;
        self.local_path_editing = false;
        self.remote_path_editing = false;
        self.pending_terminal_cmd = None;
        self.flux_details_open = false;
        self.diff.request_cancel();
        self.diff = DirDiffUi::default();
    }

    /// 轮询 SFTP 后台任务；面板未显示时也需调用以便 GUI 自动化下载完成。
    pub fn tick_sftp_jobs(
        &mut self,
        handle: &SshSessionHandle,
        ctx: &egui::Context,
        audit: &AuditLogger,
    ) {
        self.poll_xfer_progress();
        self.poll_rx(audit, crate::i18n::language(ctx));
        if !self.busy && self.rx.is_none() {
            self.flush_deferred_transfers(handle, ctx);
            self.kick_xfer_queue(handle, ctx);
            if let Some((remote, local)) = self.deferred_gui_download.take() {
                self.spawn_download(handle, remote, local, ctx);
            }
        }
    }

    fn flush_deferred_transfers(&mut self, handle: &SshSessionHandle, ctx: &egui::Context) {
        if self.busy || self.rx.is_some() {
            return;
        }
        let uploads = std::mem::take(&mut self.deferred_upload_files);
        for (local, remote) in uploads {
            self.request_upload(handle, remote, local, ctx);
        }
        let downloads = std::mem::take(&mut self.deferred_download_files);
        for (remote, local) in downloads {
            self.request_download(handle, remote, local, ctx);
        }
    }

    fn record_sftp_audit(&mut self, audit: &AuditLogger, ok: bool, detail: Option<&str>) {
        let Some((action, resource)) = self.pending_audit.take() else {
            return;
        };
        let outcome = if ok {
            AuditOutcome::Success
        } else {
            AuditOutcome::Failure
        };
        let mut ev = AuditEvent::new(AuditCategory::Session, action, outcome).with_resource(&resource);
        if let Some(d) = detail {
            ev = ev.with_detail(serde_json::json!({ "error": d }));
        }
        audit.record(ev);
        if let Some(scp_action) = action.strip_prefix("sftp.") {
            let mut ev2 = AuditEvent::new(
                AuditCategory::Session,
                format!("file.scp.{scp_action}"),
                outcome,
            )
            .with_resource(resource);
            if let Some(d) = detail {
                ev2 = ev2.with_detail(serde_json::json!({ "error": d }));
            }
            audit.record(ev2);
        }
    }

    fn poll_rx(&mut self, audit: &AuditLogger, lang: UiLanguage) {
        let Some(rx) = &self.rx else {
            return;
        };
        match rx.try_recv() {
            Ok(SftpJobResult::Listed { dir, result }) => {
                match result {
                    Ok(entries) => {
                        self.entries = entries;
                        self.apply_remote_sort();
                        self.cwd = dir.clone();
                        self.sync_remote_path_from_cwd();
                        self.list_err = None;
                        self.sync_remote_selection_after_list();
                        if !self.host_key.is_empty() {
                            self.bookmarks.touch_recent_remote(&self.host_key, &dir);
                        }
                    }
                    Err(e) => {
                        // #94 P2：列目录失败时清空旧列表，避免地址栏与内容不一致。
                        self.entries.clear();
                        self.remote_selected.clear();
                        self.list_err = Some(e);
                    }
                }
                self.busy = false;
                self.rx = None;
            }
            Ok(SftpJobResult::Msg(result)) => {
                match result {
                    Ok(msg) => {
                        self.record_sftp_audit(audit, true, None);
                        self.pending_status_ok = Some(msg);
                        self.pending_refresh_after_op = true;
                        self.refresh_local_list();
                    }
                    Err(e) => {
                        self.record_sftp_audit(audit, false, Some(&e));
                        self.pending_status_err = Some(e);
                    }
                }
                self.busy = false;
                self.rx = None;
            }
            Ok(SftpJobResult::TransferDone {
                id,
                kind,
                remote,
                result,
            }) => {
                self.xfer_progress_rx = None;
                match result {
                    Ok(TransferResult::Completed { bytes }) => {
                        self.record_sftp_audit(audit, true, None);
                        self.xfer.finish(id, XferState::Done, bytes, None);
                        let name = remote.to_string_lossy();
                        let msg = match (kind, lang) {
                            (XferKind::Upload, UiLanguage::En) => {
                                format!("Uploaded {bytes} bytes → {name}")
                            }
                            (XferKind::Upload, UiLanguage::Zh) => {
                                format!("已上传 {bytes} bytes → {name}")
                            }
                            (XferKind::Download, UiLanguage::En) => {
                                format!("Downloaded {name} → {bytes} bytes")
                            }
                            (XferKind::Download, UiLanguage::Zh) => {
                                format!("已下载 {name} → {bytes} bytes")
                            }
                        };
                        self.pending_status_ok = Some(msg);
                        self.pending_refresh_after_op = true;
                        self.refresh_local_list();
                    }
                    Ok(TransferResult::Cancelled { bytes_done }) => {
                        self.pending_audit.take();
                        self.xfer.finish(
                            id,
                            XferState::Cancelled,
                            bytes_done,
                            Some(
                                crate::i18n::Locale::from(lang)
                                    .tr("Cancelled", "已取消")
                                    .to_string(),
                            ),
                        );
                        self.pending_status_ok = Some(
                            crate::i18n::Locale::from(lang)
                                .tr("Transfer cancelled", "传输已取消")
                                .to_string(),
                        );
                    }
                    Ok(TransferResult::Skipped) => {
                        self.record_sftp_audit(audit, true, None);
                        self.xfer.finish(id, XferState::Skipped, 0, None);
                        self.pending_status_ok = Some(
                            crate::i18n::Locale::from(lang)
                                .tr("Already complete — skipped", "已完整，已跳过")
                                .to_string(),
                        );
                    }
                    Err(e) => {
                        self.record_sftp_audit(audit, false, Some(&e));
                        self.xfer
                            .finish(id, XferState::Failed, 0, Some(e.clone()));
                        self.pending_status_err = Some(e.clone());
                        if self.diff.batch_ids.contains(&id) {
                            self.diff.error = Some(e);
                        }
                    }
                }
                self.busy = false;
                self.rx = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.busy = false;
                self.rx = None;
                self.xfer_progress_rx = None;
                self.tree_busy = false;
                self.tree_cancel = None;
                self.diff.request_cancel();
                self.diff.prep_inflight = false;
                let diff_busy =
                    matches!(self.diff.phase, DiffPhase::Scanning | DiffPhase::Syncing);
                // #94 P0：worker 断开时收尾进行中的传输，避免卡在 Running。
                if self.abort_in_flight_transfers(lang) {
                    // toast 已由 abort 写入 pending_status_err
                } else {
                    self.pending_status_err = Some(
                        crate::i18n::Locale::from(lang)
                            .tr(
                                "SFTP background worker stopped unexpectedly",
                                "SFTP 后台任务异常中断",
                            )
                            .to_string(),
                    );
                }
                // #242：扫描/同步中断开必须写入 diff.error，禁止假报「两边一样」。
                if diff_busy {
                    let msg = Self::plain_diff_channel_failure(lang);
                    self.fail_dir_diff_open(msg);
                } else {
                    self.diff.cancel = None;
                }
            }
            Ok(SftpJobResult::UploadTreeReady { files }) => {
                self.busy = false;
                self.rx = None;
                self.tree_busy = false;
                self.tree_cancel = None;
                self.deferred_upload_files.extend(files);
            }
            Ok(SftpJobResult::DownloadTreeReady { files }) => {
                self.busy = false;
                self.rx = None;
                self.tree_busy = false;
                self.tree_cancel = None;
                self.deferred_download_files.extend(files);
            }
            Ok(SftpJobResult::TreeCollectErr(e)) => {
                self.busy = false;
                self.rx = None;
                self.tree_busy = false;
                self.tree_cancel = None;
                self.pending_status_err = Some(e);
            }
            Ok(SftpJobResult::RemoveMany(result)) => {
                match result {
                    Ok(msg) => {
                        self.record_sftp_audit(audit, true, None);
                        self.pending_status_ok = Some(msg);
                        self.pending_refresh_after_op = true;
                    }
                    Err(e) => {
                        self.record_sftp_audit(audit, false, Some(&e));
                        self.pending_status_err = Some(e);
                    }
                }
                self.busy = false;
                self.rx = None;
            }
            Ok(SftpJobResult::ChmodDone(result)) => {
                match result {
                    Ok(msg) => {
                        self.record_sftp_audit(audit, true, None);
                        self.pending_status_ok = Some(msg);
                        self.pending_refresh_after_op = true;
                    }
                    Err(e) => {
                        self.pending_status_err = Some(e);
                    }
                }
                self.busy = false;
                self.rx = None;
            }
            Ok(SftpJobResult::EditPrepared {
                remote,
                track_edits,
                result,
            }) => {
                self.busy = false;
                self.rx = None;
                match result {
                    Ok((local, size, mtime)) => {
                        let open_mtime = std::fs::metadata(&local).ok().and_then(|m| m.modified().ok());
                        if let Err(e) = crate::platform::open_file(&local) {
                            self.pending_status_err =
                                Some(crate::i18n::localize_backend_error(lang, &e));
                        } else if track_edits {
                            self.remote_edit = Some(RemoteEditSession {
                                remote,
                                local,
                                remote_size: size,
                                remote_mtime: mtime,
                                local_mtime_at_open: open_mtime,
                            });
                            self.edit_dirty = false;
                        }
                    }
                    Err(e) => self.pending_status_err = Some(e),
                }
            }
            Ok(SftpJobResult::EditConflictCheck {
                remote,
                local,
                session_size,
                session_mtime,
                result,
            }) => {
                self.busy = false;
                self.rx = None;
                match result {
                    Ok((cur_size, cur_mtime)) => {
                        if cur_size != session_size || cur_mtime != session_mtime {
                            self.pending_edit_conflict = Some((remote, local));
                        } else {
                            self.deferred_upload_files.push((local.clone(), remote));
                            if let Some(session) = self.remote_edit.as_mut() {
                                session.remote_size = cur_size;
                                session.remote_mtime = cur_mtime;
                                session.local_mtime_at_open =
                                    std::fs::metadata(&local).ok().and_then(|m| m.modified().ok());
                                self.edit_dirty = false;
                            }
                        }
                    }
                    Err(e) => self.pending_status_err = Some(e),
                }
            }
            Ok(SftpJobResult::DiffScan { gen, outcome }) => {
                self.busy = false;
                self.rx = None;
                self.diff.cancel = None;
                if gen == self.diff.scan_gen {
                    match outcome {
                        DiffScanOutcome::Done { rows, remote_root } => {
                            if self.diff.open {
                                self.diff.remote_root = remote_root;
                                self.diff.checked = default_checks(&rows);
                                self.diff.rows = rows;
                                self.diff.phase = DiffPhase::Ready;
                                self.diff.error = None;
                            } else {
                                self.diff.phase = DiffPhase::Idle;
                                self.diff.rows.clear();
                                self.diff.checked.clear();
                            }
                        }
                        DiffScanOutcome::Cancelled => {
                            self.diff.rows.clear();
                            self.diff.checked.clear();
                            self.diff.phase = if self.diff.open {
                                DiffPhase::Ready
                            } else {
                                DiffPhase::Idle
                            };
                            if self.diff.open {
                                // #242：取消后空列表不可走「两边一样」；写入可重试说明。
                                let msg = crate::i18n::Locale::from(lang)
                                    .tr(
                                        "Compare cancelled. Tap Compare again to retry, or Back to the file list.",
                                        "对比已取消。可点「重新对比」再试，或「返回」回文件列表。",
                                    )
                                    .to_string();
                                self.diff.error = Some(msg.clone());
                                self.pending_status_ok = Some(
                                    crate::i18n::Locale::from(lang)
                                        .tr("Compare cancelled", "对比已取消")
                                        .to_string(),
                                );
                            }
                        }
                        DiffScanOutcome::Failed(e) => {
                            let msg =
                                Self::present_diff_failure(lang, "Compare failed", "对比失败", &e);
                            self.diff.rows.clear();
                            self.diff.checked.clear();
                            self.diff.error = Some(msg.clone());
                            self.diff.phase = if self.diff.open {
                                DiffPhase::Ready
                            } else {
                                DiffPhase::Idle
                            };
                            self.pending_status_err = Some(msg);
                        }
                    }
                }
            }
            Ok(SftpJobResult::DiffPrep { gen, outcome }) => {
                self.busy = false;
                self.rx = None;
                self.diff.cancel = None;
                self.diff.prep_inflight = false;
                if gen == self.diff.prep_gen {
                    match outcome {
                        DiffPrepOutcome::Ready {
                            upload,
                            copies,
                            skipped_existing,
                        } => {
                            if !skipped_existing.is_empty() {
                                let note = format_existing_note(lang, &skipped_existing);
                                match self.diff.skip_note.as_mut() {
                                    Some(cur) => {
                                        cur.push('\n');
                                        cur.push_str(&note);
                                    }
                                    None => self.diff.skip_note = Some(note.clone()),
                                }
                                self.pending_status_warn = Some(note);
                            }
                            if copies.is_empty() {
                                self.diff.phase = if self.diff.open {
                                    DiffPhase::Ready
                                } else {
                                    DiffPhase::Idle
                                };
                                if skipped_existing.is_empty() {
                                    self.pending_status_ok = Some(
                                        crate::i18n::Locale::from(lang)
                                            .tr("Folders created", "目录已创建")
                                            .to_string(),
                                    );
                                }
                                self.pending_refresh_after_op = true;
                            } else {
                                let kind = if upload {
                                    XferKind::Upload
                                } else {
                                    XferKind::Download
                                };
                                let local_root = self.diff.local_root.clone();
                                let remote_root = self.diff.remote_root.clone();
                                self.diff.batch_ids.clear();
                                for (local, remote, size, _rel) in copies {
                                    let id = self.xfer.push_sync(
                                        kind,
                                        local,
                                        remote,
                                        size,
                                        local_root.clone(),
                                        remote_root.clone(),
                                    );
                                    self.diff.batch_ids.push(id);
                                }
                                self.diff.phase = DiffPhase::Syncing;
                            }
                        }
                        DiffPrepOutcome::Cancelled => {
                            self.diff.phase = if self.diff.open {
                                DiffPhase::Ready
                            } else {
                                DiffPhase::Idle
                            };
                            self.pending_status_ok = Some(
                                crate::i18n::Locale::from(lang)
                                    .tr("Sync cancelled", "同步已取消")
                                    .to_string(),
                            );
                        }
                        DiffPrepOutcome::Failed(e) => {
                            let msg =
                                Self::present_diff_failure(lang, "Sync failed", "同步失败", &e);
                            self.diff.error = Some(msg.clone());
                            self.diff.phase = if self.diff.open {
                                DiffPhase::Ready
                            } else {
                                DiffPhase::Idle
                            };
                            self.pending_status_err = Some(msg);
                        }
                    }
                }
            }
        }
        self.settle_dir_sync();
    }

    fn list_local_dir(path: &Path) -> Result<Vec<LocalEntry>, String> {
        let read = std::fs::read_dir(path)
            .map_err(|e| format!("Failed to read local directory {}: {}", path.display(), e))?;
        let mut result = Vec::new();
        for ent in read {
            let ent = ent.map_err(|e| format!("read_dir entry: {}", e))?;
            let name = ent.file_name().to_string_lossy().to_string();
            if name == "." || name == ".." {
                continue;
            }
            let full = ent.path();
            let meta = ent.metadata().ok();
            let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
            let size = if is_dir {
                0
            } else {
                meta.as_ref().map(|m| m.len()).unwrap_or(0)
            };
            let modified = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(system_time_to_utc)
                .unwrap_or_else(Utc::now);
            result.push(LocalEntry {
                name,
                is_dir,
                size,
                modified,
                path: full,
            });
        }
        Ok(result)
    }

    fn apply_local_sort(&mut self) {
        sort_local_entries(&mut self.local_entries, self.local_sort);
    }

    fn apply_remote_sort(&mut self) {
        sort_remote_entries(&mut self.entries, self.remote_sort);
    }

    /// 展开 `~` / `~/…` / `~\…` 为本机绝对路径（Win 走 USERPROFILE，不用字面 `~/Downloads`）。
    fn expand_local_path(raw: &str) -> PathBuf {
        let s = raw.trim();
        let home = crate::platform::home_dir();
        if s == "~" {
            return home.unwrap_or_else(|| PathBuf::from(s));
        }
        if let Some(rest) = s
            .strip_prefix("~/")
            .or_else(|| s.strip_prefix("~\\"))
        {
            if let Some(h) = home {
                return h.join(rest);
            }
        }
        PathBuf::from(s)
    }

    /// 把可能含字面 `~/…` 的 Path 收成绝对/盘符路径（#269：先展开 tilde，再拼 cwd）。
    ///
    /// `PathBuf::from("~/Downloads")` 在 Win/Unix 都不是 absolute；若先 `cwd.join` 会变成
    /// `C:\…\~/Downloads`，路径栏仍露出字面 tilde。
    fn absolute_local_path(path: &Path) -> PathBuf {
        let raw = path.to_string_lossy();
        let expanded = if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
            Self::expand_local_path(&raw)
        } else {
            path.to_path_buf()
        };
        if expanded.is_absolute() {
            expanded
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(&expanded))
                .unwrap_or(expanded)
        }
    }

    /// 本机路径栏展示：始终用绝对/盘符形式，不用 `~/…`（#250/#269）。
    fn local_path_display(path: &Path) -> String {
        let abs = Self::absolute_local_path(path);
        let s = abs.to_string_lossy().into_owned();
        if s == "~" || s.starts_with("~/") || s.starts_with("~\\") {
            return Self::expand_local_path(&s).to_string_lossy().into_owned();
        }
        s
    }

    /// #469：人话错误按词组预折行，避免「请换路径」等从字中间拆开。
    /// 不改 localize_* 返回值，只在绘制时插入换行。
    fn paint_list_error_label(ui: &mut egui::Ui, theme: &Theme, msg: &str, small: bool) {
        let wrapped = crate::ui::cloud_sync_panel::cjk_wrap_lines(
            ui,
            theme,
            msg,
            crate::ui::cloud_sync_panel::SFTP_LIST_ERROR_ZH_PHRASES,
            ui.available_width(),
        );
        let mut rt = egui::RichText::new(wrapped).color(theme.red_color());
        if small {
            rt = rt.small();
        }
        ui.label(rt);
    }

    fn localize_local_list_error(ctx: &egui::Context, msg: &str) -> String {
        // #440 点查：实机错误为 `[SFTP3] permission denied`（小写 p、含前缀），
        // 大小写敏感 contains 对不上——改用小写化匹配。
        if msg.to_lowercase().contains("permission denied") {
            return crate::i18n::tr(
                ctx,
                "No permission to read this folder. Pick another path or tap ↑ Parent.",
                "没有权限读取该目录，请换路径或点「上级」返回。",
            )
            .to_string();
        }
        if msg.contains("No such file") || msg.contains("not found") {
            return crate::i18n::tr(
                ctx,
                "Folder does not exist. Check the path and try again.",
                "目录不存在，请检查路径后重试。",
            )
            .to_string();
        }
        if msg.contains("Failed to read local directory") || msg.contains("read_dir entry") {
            return crate::i18n::tr(
                ctx,
                "Couldn't read this folder. Check the path and permissions.",
                "无法读取该目录，请检查路径和权限。",
            )
            .to_string();
        }
        // Fall back to shared backend-error map (EN stays as-is).
        crate::i18n::localize_backend_error(crate::i18n::language(ctx), msg)
    }

    fn try_navigate_local_path(&mut self, ctx: &egui::Context) {
        let raw = self.local_path_edit.trim();
        if raw.is_empty() {
            self.local_list_err = Some(
                crate::i18n::tr(ctx, "Enter a folder path.", "请输入目录路径。").to_string(),
            );
            return;
        }
        // components() 重组可合并重复分隔符与末尾斜杠(`/a//b/` → `/a/b`)。
        let p: PathBuf = Self::expand_local_path(raw).components().collect();
        if !p.exists() {
            self.local_list_err = Some(
                Self::localize_local_list_error(ctx, "No such file or directory"),
            );
            return;
        }
        if !p.is_dir() {
            self.local_list_err = Some(
                crate::i18n::tr(ctx, "Not a folder.", "不是文件夹。").to_string(),
            );
            return;
        }
        self.local_cwd = p.clone();
        self.sync_local_path_from_cwd();
        self.bookmarks.touch_recent_local(&p);
        self.refresh_local_list();
    }

    fn refresh_local_list(&mut self) {
        match Self::list_local_dir(&self.local_cwd) {
            Ok(entries) => {
                self.local_entries = entries;
                self.apply_local_sort();
                self.local_list_err = None;
                self.bookmarks.touch_recent_local(&self.local_cwd);
                self.remember_local_dir();
                self.sync_local_selection_after_list();
            }
            Err(e) => {
                self.local_entries.clear();
                self.local_selected.clear();
                self.local_list_err = Some(e);
            }
        }
    }

    fn remember_local_dir(&mut self) {
        if !self.host_key.is_empty() {
            self.last_local_by_host
                .insert(self.host_key.clone(), self.local_cwd.clone());
        }
    }

    /// 打开面板时的本机目录：本次运行里该主机上次浏览的目录 → 偏好「默认本地目录」→ 系统下载目录。
    fn initial_local_dir(&mut self, ctx: &egui::Context, t: &TerminalView) -> PathBuf {
        let generation = crate::core::local_dir::generation();
        if generation != self.last_local_generation {
            self.last_local_generation = generation;
            self.last_local_by_host.clear();
        }
        if let Some(p) = self.last_local_by_host.get(&self.host_key) {
            let abs = Self::absolute_local_path(p);
            if abs.is_dir() {
                return abs;
            }
        }
        let resolved = t.download_dir();
        if let Some(missing) = &resolved.missing {
            self.pending_status_warn = Some(match crate::i18n::language(ctx) {
                crate::i18n::UiLanguage::En => format!(
                    "Default local folder {} not found; showing {} instead.",
                    missing.display(),
                    resolved.dir.display()
                ),
                crate::i18n::UiLanguage::Zh => format!(
                    "默认本地目录 {} 不存在，已改用 {}。",
                    missing.display(),
                    resolved.dir.display()
                ),
            });
        }
        Self::absolute_local_path(&resolved.dir)
    }

    fn sync_local_path_from_cwd(&mut self) {
        self.local_cwd = Self::absolute_local_path(&self.local_cwd);
        self.local_path_edit = Self::local_path_display(&self.local_cwd);
    }

    fn sync_remote_path_from_cwd(&mut self) {
        self.path_edit = self.cwd.to_string_lossy().into_owned();
    }

    fn localize_list_error(ctx: &egui::Context, msg: &str) -> String {
        if crate::ssh::sftp::is_sftp_would_block_message(msg) {
            return crate::i18n::tr(
                ctx,
                "SFTP channel busy (shell is using the connection). Wait a moment and tap Refresh.",
                "SFTP 通道繁忙（终端正在占用连接），请稍候再点「刷新」重试。",
            )
            .to_string();
        }
        // #94 P1：与本机列目录同口径的人话，再落到共享 backend 映射。
        if msg.contains("Failed to create SFTP channel") {
            return crate::i18n::tr(
                ctx,
                "SFTP subsystem unavailable. Check sshd Subsystem sftp and try again.",
                "SFTP 子系统不可用。请检查远端 sshd 的 Subsystem sftp 后重试。",
            )
            .to_string();
        }
        // #440 点查：实机错误为 `[SFTP3] permission denied`（小写 p、含前缀），
        // 大小写敏感 contains 对不上——改用小写化匹配。
        if msg.to_lowercase().contains("permission denied") {
            return crate::i18n::tr(
                ctx,
                "No permission to read this folder. Pick another path or tap ↑ Parent.",
                "没有权限读取该目录，请换路径或点「上级」返回。",
            )
            .to_string();
        }
        if msg.contains("No such file") || msg.contains("not found") {
            return crate::i18n::tr(
                ctx,
                "Folder does not exist. Check the path and try again.",
                "目录不存在，请检查路径后重试。",
            )
            .to_string();
        }
        crate::i18n::localize_backend_error(crate::i18n::language(ctx), msg)
    }

    /// #94 P0：断连或 worker 挂掉时收尾 Queued/Running；有工作则返回 true 并写入 toast。
    fn abort_in_flight_transfers(&mut self, lang: UiLanguage) -> bool {
        let msg = crate::i18n::Locale::from(lang)
            .tr(
                "Connection lost — transfer aborted",
                "连接已断开，传输已中止",
            )
            .to_string();
        if self.xfer.fail_all_in_flight(msg.clone()) {
            self.pending_status_err = Some(msg);
            true
        } else {
            false
        }
    }

    /// 会话不可用（门闩 Disconnected / 无 handle）时收尾传输与 busy 态。
    fn on_session_unavailable(&mut self, lang: UiLanguage) {
        let diff_busy = matches!(self.diff.phase, DiffPhase::Scanning | DiffPhase::Syncing);
        if !(self.xfer.has_work() || self.busy || self.rx.is_some() || self.tree_busy || diff_busy)
        {
            return;
        }
        self.diff.request_cancel();
        self.rx = None;
        self.xfer_progress_rx = None;
        self.busy = false;
        self.tree_busy = false;
        self.tree_cancel = None;
        self.diff.prep_inflight = false;
        let _ = self.abort_in_flight_transfers(lang);
        // #242：会话不可用时扫描/同步中断 → error 态，禁止假报无差异。
        if diff_busy {
            let msg = crate::i18n::Locale::from(lang)
                .tr(
                    "Compare couldn't finish — the session is unavailable. Tap Compare again after reconnecting, or Back to the file list.",
                    "对比没做完：当前会话不可用。重连后可点「重新对比」，或「返回」回文件列表。",
                )
                .to_string();
            self.fail_dir_diff_open(msg);
        } else {
            self.diff.cancel = None;
        }
    }


    /// 地址栏 Enter / Go：busy 时提示，不静默吞掉（#94 P2）。
    fn try_spawn_list_from_path_edit(&mut self, handle: &SshSessionHandle, ctx: &egui::Context) {
        if self.busy {
            self.pending_status_warn = Some(
                crate::i18n::tr(
                    ctx,
                    "Please wait for the current SFTP operation to finish.",
                    "请等待当前 SFTP 操作完成后再试。",
                )
                .to_string(),
            );
            return;
        }
        self.spawn_list(handle, Self::remote_path_from_input(&self.path_edit), ctx);
    }

    /// 通过 shell 泵命令队列下发 SFTP 任务，避免与 PTY 读循环并发占用 libssh2 session。
    fn enqueue<F>(&mut self, handle: &SshSessionHandle, ctx: &egui::Context, job: F)
    where
        F: FnOnce(&::ssh2::Session) -> SftpJobResult + Send + 'static,
    {
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx2 = ctx.clone();
        let result = handle.enqueue_session_job(move |session| {
            let outcome = job(session);
            let _ = tx.send(outcome);
            ctx2.request_repaint();
        });
        if let Err(e) = result {
            self.busy = false;
            self.rx = None;
            self.pending_status_err = Some(e);
        }
    }

    /// OpenSSH 在 Windows 上会把盘符解析成 `/C:/Users/...`，界面上收成 `C:/Users/...`。
    /// 同时合并重复斜杠、去掉末尾斜杠(`//root/` → `/root`)，根目录保持 `/`。
    fn normalize_remote_path(path: PathBuf) -> PathBuf {
        let raw = path.to_string_lossy().replace('\\', "/");
        let s = Self::collapse_slashes(&raw);
        let bytes = s.as_bytes();
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
        {
            return PathBuf::from(&s[1..]);
        }
        PathBuf::from(s)
    }

    fn collapse_slashes(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut prev_slash = false;
        for ch in raw.chars() {
            if ch == '/' {
                if prev_slash {
                    continue;
                }
                prev_slash = true;
            } else {
                prev_slash = false;
            }
            out.push(ch);
        }
        if out.len() > 1 && out.ends_with('/') && !out.ends_with(":/") {
            out.pop();
        }
        out
    }

    /// 地址栏输入的远端路径：去空白并规范化；空输入保持 `.`(登录目录)。
    fn remote_path_from_input(raw: &str) -> PathBuf {
        let t = raw.trim();
        if t.is_empty() {
            return PathBuf::from(".");
        }
        Self::normalize_remote_path(PathBuf::from(t))
    }

    /// `.` 和空路径的上一层是 `..`，不能用 `Path::parent()`（会变成空路径，列表被清空）。
    fn remote_parent_dir(cwd: &Path) -> PathBuf {
        let text = cwd.to_string_lossy();
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed == "." {
            return PathBuf::from("..");
        }
        if trimmed == "/" || trimmed == "\\" {
            return PathBuf::from("/");
        }
        match cwd.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
            _ => PathBuf::from("/"),
        }
    }

    fn spawn_list(&mut self, handle: &SshSessionHandle, dir: PathBuf, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.enqueue(handle, ctx, move |session| {
            let client = match SftpClient::new(session) {
                Ok(client) => client,
                Err(e) => {
                    return SftpJobResult::Listed {
                        dir,
                        result: Err(e),
                    };
                }
            };
            let result = client.list_dir(&dir);
            let dir = if result.is_ok() {
                Self::normalize_remote_path(client.realpath(&dir).unwrap_or(dir))
            } else {
                dir
            };
            SftpJobResult::Listed { dir, result }
        });
    }

    /// GUI 自动化 / 兼容入口：直接入队覆盖上传。
    fn spawn_upload(
        &mut self,
        handle: &SshSessionHandle,
        remote: PathBuf,
        local: PathBuf,
        ctx: &egui::Context,
    ) {
        self.enqueue_xfer(handle, XferKind::Upload, local, remote, WriteMode::Overwrite, ctx);
    }

    /// GUI 自动化 / 兼容入口：直接入队覆盖下载。
    fn spawn_download(
        &mut self,
        handle: &SshSessionHandle,
        remote: PathBuf,
        local: PathBuf,
        ctx: &egui::Context,
    ) {
        self.enqueue_xfer(handle, XferKind::Download, local, remote, WriteMode::Overwrite, ctx);
    }

    fn kick_xfer_queue(&mut self, handle: &SshSessionHandle, ctx: &egui::Context) {
        if self.busy || self.rx.is_some() {
            return;
        }
        let Some(item) = self.xfer.take_next_queued() else {
            return;
        };
        let id = item.id;
        let kind = item.kind;
        let local = item.local.clone();
        let remote = item.remote.clone();
        let mode = item.mode;
        let guard_local = item.guard_local.clone();
        let guard_remote = item.guard_remote.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.xfer.cancel = Some(cancel.clone());
        let (prog_tx, prog_rx) = mpsc::sync_channel::<XferProgressEvent>(16);
        self.xfer_progress_rx = Some(prog_rx);
        self.busy = true;
        let audit_action = match kind {
            XferKind::Upload => "sftp.upload",
            XferKind::Download => "sftp.download",
        };
        self.pending_audit = Some((audit_action, remote.to_string_lossy().into_owned()));
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx2 = ctx.clone();
        let result = handle.enqueue_session_job(move |session| {
            let outcome = (|| -> Result<TransferResult, String> {
                let client = SftpClient::new(session)?;
                let mut last_report = Instant::now();
                let mut on_progress = |p: TransferProgress| {
                    let now = Instant::now();
                    if now.duration_since(last_report).as_millis() >= 80 || p.done == p.total {
                        let _ = prog_tx.try_send(XferProgressEvent {
                            id,
                            done: p.done,
                            total: p.total,
                        });
                        last_report = now;
                        ctx2.request_repaint();
                    }
                };
                match kind {
                    XferKind::Upload => client.upload_ex(
                        &local,
                        &remote,
                        mode,
                        Some(&cancel),
                        &mut on_progress,
                        guard_remote.as_deref(),
                    ),
                    XferKind::Download => client.download_ex(
                        &remote,
                        &local,
                        mode,
                        Some(&cancel),
                        &mut on_progress,
                        guard_local.as_deref(),
                    ),
                }
            })();
            let _ = tx.send(SftpJobResult::TransferDone {
                id,
                kind,
                remote,
                result: outcome,
            });
            ctx2.request_repaint();
        });
        if let Err(e) = result {
            self.busy = false;
            self.rx = None;
            self.xfer_progress_rx = None;
            self.xfer.finish(id, XferState::Failed, 0, Some(e.clone()));
            self.pending_status_err = Some(e);
        }
    }

    fn poll_xfer_progress(&mut self) {
        let Some(rx) = &self.xfer_progress_rx else {
            return;
        };
        while let Ok(ev) = rx.try_recv() {
            self.xfer.mark_running_progress(ev.id, ev.done, ev.total);
        }
    }

    fn handle_xfer_strip_action(
        &mut self,
        action: XferStripAction,
        handle: &SshSessionHandle,
        ctx: &egui::Context,
    ) {
        match action {
            XferStripAction::None => {}
            XferStripAction::CancelActive => self.xfer.request_cancel_active(),
            XferStripAction::Retry(id) => {
                self.xfer.retry_failed(id);
                self.kick_xfer_queue(handle, ctx);
            }
            XferStripAction::Remove(id) => self.xfer.remove(id),
            XferStripAction::PruneFinished => self.xfer.prune_finished(),
        }
    }

    /// Windows/macOS GUI E2E：由 `MISTTERM_GUI_AUTOMATION=1` 启用，配合 Ctrl+Shift+F9/F10。
    pub fn gui_automation_enabled() -> bool {
        matches!(
            std::env::var("MISTTERM_GUI_AUTOMATION").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE")
        )
    }

    /// GUI 自动化：本机 E2E / ZMODEM 上传文件路径。
    pub fn gui_automation_zmodem_local_path() -> Option<PathBuf> {
        if !Self::gui_automation_enabled() {
            return None;
        }
        if let Ok(p) = std::env::var("MISTTERM_ZMODEM_E2E_LOCAL") {
            let pb = PathBuf::from(p.trim());
            if pb.is_file() {
                return Some(pb);
            }
        }
        Self::gui_automation_e2e_local_path()
    }

    /// GUI 自动化：本机 E2E 文件路径(默认本地目录或 `%TEMP%/mistterm_downloads` 下的 `<MISTTERM_E2E_FILE>`)。
    pub fn gui_automation_e2e_local_path() -> Option<PathBuf> {
        if !Self::gui_automation_enabled() {
            return None;
        }
        let name = Self::env_e2e_filename()?;
        [
            crate::core::local_dir::current().dir,
            std::env::temp_dir().join("mistterm_downloads"),
        ]
        .into_iter()
        .map(|dir| dir.join(&name))
        .find(|path| path.exists())
    }

    fn env_e2e_filename() -> Option<String> {
        std::env::var("MISTTERM_E2E_FILE")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn pick_local_by_name(entries: &[LocalEntry], name: &str) -> Option<PathBuf> {
        entries
            .iter()
            .find(|e| e.name == name && !e.is_dir)
            .map(|e| e.path.clone())
    }

    fn pick_remote_by_name(entries: &[SftpEntry], name: &str) -> Option<PathBuf> {
        entries
            .iter()
            .find(|e| e.name == name && !e.is_dir)
            .map(|e| e.path.clone())
    }

    /// GUI 自动化：上传 `MISTTERM_E2E_FILE`(或首个本机文件)。
    pub fn run_gui_automation_upload(
        &mut self,
        ctx: &egui::Context,
        handle: &SshSessionHandle,
    ) {
        if self.busy {
            return;
        }
        self.refresh_local_list();
        if let Some(name) = Self::env_e2e_filename() {
            if let Some(path) = Self::pick_local_by_name(&self.local_entries, &name) {
                self.local_selected.set_only(path);
            }
        } else if self.local_selected.is_empty() {
            if let Some(e) = self.local_entries.iter().find(|e| !e.is_dir) {
                self.local_selected.set_only(e.path.clone());
            }
        }
        if let Some((remote, local)) = self.local_upload_job() {
            self.spawn_upload(handle, remote, local, ctx);
        } else {
            let lang = crate::i18n::language(ctx);
            self.pending_status_err = Some(match lang {
                UiLanguage::En => "GUI automation: no local file selected for upload".into(),
                UiLanguage::Zh => "GUI 自动化：未找到可上传的本机文件".into(),
            });
        }
    }

    /// GUI 自动化：下载 `MISTTERM_E2E_FILE`(或首个远端文件)。
    pub fn run_gui_automation_download(
        &mut self,
        ctx: &egui::Context,
        handle: &SshSessionHandle,
    ) {
        let filename = Self::env_e2e_filename();
        let remote = if let Some(name) = filename.as_deref().filter(|s| !s.is_empty()) {
            if let Some(path) = Self::pick_remote_by_name(&self.entries, name) {
                path
            } else {
                self.cwd.join(name)
            }
        } else if let Some(path) = self.remote_selected.primary().cloned() {
            path
        } else {
            self.entries
                .iter()
                .find(|e| !e.is_dir)
                .map(|e| e.path.clone())
                .unwrap_or_else(|| self.cwd.join("download.bin"))
        };
        let local = self.local_cwd.join(
            remote
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("download.bin"),
        );
        if self.busy {
            self.deferred_gui_download = Some((remote, local));
            return;
        }
        self.spawn_download(handle, remote, local, ctx);
    }

    fn show_mkdir_dialog_ui(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        handle: &SshSessionHandle,
    ) {
        if !self.show_mkdir_dialog {
            return;
        }
        let mut open = true;
        let mut should_close = false;
        let mut do_create = false;
        let mkdir_id = egui::Id::unique("sftp_mkdir_modal_name");
        let mkdir_hint = crate::i18n::tr(ctx, "New folder name", "新建目录名");
        let can_create = !self.busy && !self.mkdir_name.trim().is_empty();
        let modal_sz = layout_util::modal_confirm_size(ctx);
        let cwd_label = self.cwd.to_string_lossy();
        let resp = crate::ui::chrome::modal_window("sftp_mkdir_modal", theme, ctx)
            .open(&mut open)
            .default_pos(layout_util::modal_center_pos(ctx, modal_sz))
            .movable(true)
            .resizable(false)
            .fixed_size(modal_sz)
            .show(ctx, |ui| {
                crate::ui::chrome::modal_content_frame(theme).show(ui, |ui| {
                    crate::ui::layout_util::with_split_pane_field_text_pad(ui, |ui| {
                    if crate::ui::chrome::modal_header(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "New folder", "新建目录"),
                        crate::ui::chrome::modal_title_font_size(theme),
                    ) {
                        should_close = true;
                    }
                    ui.label(
                        egui::RichText::new(format!(
                            "{} {}",
                            crate::i18n::tr(ctx, "Location:", "位置："),
                            cwd_label,
                        ))
                        .size(theme.font_size_small())
                        .color(theme.text_tertiary()),
                    );
                    ui.add_space(theme.spacing_md());
                    crate::ui::chrome::form_singleline_field(
                        ui,
                        theme,
                        mkdir_id,
                        &mut self.mkdir_name,
                        mkdir_hint,
                        ui.available_width().max(160.0),
                        false,
                    );
                    ui.add_space(theme.spacing_lg());
                    crate::ui::chrome::modal_footer_actions(ui, theme, |ui, th| {
                        if crate::ui::chrome::modal_primary_icon_button(
                            ui,
                            th,
                            crate::ui::icons::IconId::Plus,
                            crate::i18n::tr(ctx, "Create", "创建"),
                        )
                        .clicked()
                            && can_create
                        {
                            do_create = true;
                            should_close = true;
                        }
                        if crate::ui::chrome::modal_secondary_icon_button(
                            ui,
                            th,
                            crate::ui::icons::IconId::Cross,
                            crate::i18n::tr(ctx, "Cancel", "取消"),
                        )
                        .clicked()
                        {
                            should_close = true;
                        }
                    });
                    });
                })
            });
        if let Some(inner) = resp {
            crate::ui::chrome::raise_window_response(ctx, &inner.response);
        }
        ctx.memory_mut(|m| m.request_focus(mkdir_id));
        if do_create {
            let p = self.cwd.join(self.mkdir_name.trim());
            self.mkdir_name.clear();
            self.spawn_mkdir(handle, p, ctx);
        }
        if !open || should_close {
            self.show_mkdir_dialog = false;
            if !do_create {
                self.mkdir_name.clear();
            }
        }
    }

    fn show_rename_dialog_ui(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        handle: &SshSessionHandle,
    ) {
        if !self.show_rename_dialog {
            return;
        }
        let mut open = true;
        let mut should_close = false;
        let mut do_rename = false;
        let rename_id = egui::Id::unique("sftp_rename_modal_name");
        let rename_hint = crate::i18n::tr(ctx, "New name", "新名称");
        let can_rename = !self.busy && !self.rename_name.trim().is_empty();
        let modal_sz = layout_util::modal_confirm_size(ctx);
        let from_label = self
            .rename_from
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let resp = crate::ui::chrome::modal_window("sftp_rename_modal", theme, ctx)
            .open(&mut open)
            .default_pos(layout_util::modal_center_pos(ctx, modal_sz))
            .movable(true)
            .resizable(false)
            .fixed_size(modal_sz)
            .show(ctx, |ui| {
                crate::ui::chrome::modal_content_frame(theme).show(ui, |ui| {
                    crate::ui::layout_util::with_split_pane_field_text_pad(ui, |ui| {
                    if crate::ui::chrome::modal_header(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Rename", "重命名"),
                        crate::ui::chrome::modal_title_font_size(theme),
                    ) {
                        should_close = true;
                    }
                    ui.label(
                        egui::RichText::new(format!(
                            "{} {}",
                            crate::i18n::tr(ctx, "Current:", "当前："),
                            from_label,
                        ))
                        .size(theme.font_size_small())
                        .color(theme.text_tertiary()),
                    );
                    ui.add_space(theme.spacing_md());
                    crate::ui::chrome::form_singleline_field(
                        ui,
                        theme,
                        rename_id,
                        &mut self.rename_name,
                        rename_hint,
                        ui.available_width().max(160.0),
                        false,
                    );
                    ui.add_space(theme.spacing_lg());
                    crate::ui::chrome::modal_footer_actions(ui, theme, |ui, th| {
                        if crate::ui::chrome::modal_primary_icon_button(
                            ui,
                            th,
                            crate::ui::icons::IconId::Check,
                            crate::i18n::tr(ctx, "Rename", "重命名"),
                        )
                        .clicked()
                            && can_rename
                        {
                            do_rename = true;
                            should_close = true;
                        }
                        if crate::ui::chrome::modal_secondary_icon_button(
                            ui,
                            th,
                            crate::ui::icons::IconId::Cross,
                            crate::i18n::tr(ctx, "Cancel", "取消"),
                        )
                        .clicked()
                        {
                            should_close = true;
                        }
                    });
                    });
                })
            });
        if let Some(inner) = resp {
            crate::ui::chrome::raise_window_response(ctx, &inner.response);
        }
        ctx.memory_mut(|m| m.request_focus(rename_id));
        if do_rename {
            if let Some(from) = self.rename_from.take() {
                let new_name = self.rename_name.trim().to_string();
                self.rename_name.clear();
                let parent = from.parent().map(PathBuf::from).unwrap_or_else(|| self.cwd.clone());
                let to = parent.join(new_name);
                self.spawn_rename(handle, from, to, ctx);
            }
        }
        if !open || should_close {
            self.show_rename_dialog = false;
            if !do_rename {
                self.rename_from = None;
                self.rename_name.clear();
            }
        }
    }

    fn show_chmod_dialog_ui(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        handle: &SshSessionHandle,
    ) {
        if !self.show_chmod_dialog {
            return;
        }
        let paths: Vec<PathBuf> = self.remote_selected.paths_vec();
        if paths.is_empty() {
            self.show_chmod_dialog = false;
            return;
        }
        let perm_hint = self
            .remote_selected
            .primary()
            .and_then(|p| self.entries.iter().find(|e| &e.path == p))
            .map(|e| e.permissions.clone())
            .unwrap_or_default();
        let mut open = true;
        let mut should_close = false;
        let mut do_apply = false;
        let oct_id = egui::Id::unique("sftp_chmod_octal");
        let modal_sz = layout_util::modal_confirm_size(ctx);
        let resp = crate::ui::chrome::modal_window("sftp_chmod_modal", theme, ctx)
            .open(&mut open)
            .default_pos(layout_util::modal_center_pos(ctx, modal_sz))
            .movable(true)
            .resizable(false)
            .fixed_size(modal_sz)
            .show(ctx, |ui| {
                crate::ui::chrome::modal_content_frame(theme).show(ui, |ui| {
                    crate::ui::layout_util::with_split_pane_field_text_pad(ui, |ui| {
                    if crate::ui::chrome::modal_header(
                        ui,
                        theme,
                        crate::i18n::tr(ctx, "Permissions", "权限"),
                        crate::ui::chrome::modal_title_font_size(theme),
                    ) {
                        should_close = true;
                    }
                    ui.label(
                        egui::RichText::new(format!(
                            "{} {}  ·  {} {}",
                            crate::i18n::tr(ctx, "Current:", "当前："),
                            perm_hint,
                            crate::i18n::tr(ctx, "Items:", "项数："),
                            paths.len(),
                        ))
                        .size(theme.font_size_small())
                        .color(theme.text_tertiary()),
                    );
                    ui.add_space(theme.spacing_md());
                    ui.label(crate::i18n::tr(ctx, "Octal (e.g. 644)", "八进制（如 644）"));
                    crate::ui::chrome::form_singleline_field(
                        ui,
                        theme,
                        oct_id,
                        &mut self.chmod_octal,
                        "644",
                        ui.available_width().max(120.0),
                        false,
                    );
                    crate::ui::chrome::form_checkbox(
                        ui,
                        theme,
                        &mut self.chmod_recursive,
                        crate::i18n::tr(ctx, "Include subfolders", "包含子目录"),
                    );
                    if self.pending_chmod_recursive_confirm && self.chmod_recursive {
                        ui.label(
                            egui::RichText::new(crate::i18n::tr(
                                ctx,
                                "Recursive chmod affects many files. Confirm again.",
                                "递归改权限影响范围大，请再次确认。",
                            ))
                            .small()
                            .color(theme.amber_color()),
                        );
                    }
                    ui.add_space(theme.spacing_lg());
                    crate::ui::chrome::modal_footer_actions(ui, theme, |ui, th| {
                        if crate::ui::chrome::modal_primary_icon_button(
                            ui,
                            th,
                            crate::ui::icons::IconId::Check,
                            crate::i18n::tr(ctx, "Apply", "应用"),
                        )
                        .clicked()
                        {
                            do_apply = true;
                        }
                        if crate::ui::chrome::modal_secondary_icon_button(
                            ui,
                            th,
                            crate::ui::icons::IconId::Cross,
                            crate::i18n::tr(ctx, "Cancel", "取消"),
                        )
                        .clicked()
                        {
                            should_close = true;
                        }
                    });
                    });
                })
            });
        if let Some(inner) = resp {
            crate::ui::chrome::raise_window_response(ctx, &inner.response);
        }
        if do_apply {
            if self.chmod_recursive && !self.pending_chmod_recursive_confirm {
                self.pending_chmod_recursive_confirm = true;
            } else if let Some(mode) = Self::parse_octal_mode(&self.chmod_octal) {
                should_close = true;
                self.show_chmod_dialog = false;
                self.pending_chmod_recursive_confirm = false;
                self.spawn_chmod(handle, paths, mode, self.chmod_recursive, ctx);
            } else {
                self.pending_status_err = Some(
                    crate::i18n::tr(ctx, "Invalid octal mode", "八进制权限无效").to_string(),
                );
            }
        }
        if !open || should_close {
            self.show_chmod_dialog = false;
            self.pending_chmod_recursive_confirm = false;
        }
    }

    fn spawn_rename(
        &mut self,
        handle: &SshSessionHandle,
        from: PathBuf,
        to: PathBuf,
        ctx: &egui::Context,
    ) {
        if self.busy {
            return;
        }
        if from == to {
            return;
        }
        self.busy = true;
        self.pending_audit = Some(("sftp.rename", to.to_string_lossy().into_owned()));
        let lang = crate::i18n::language(ctx);
        self.enqueue(handle, ctx, move |session| {
            let msg = (|| -> Result<String, String> {
                let client = SftpClient::new(session)?;
                client.rename(&from, &to)?;
                Ok(match lang {
                    UiLanguage::En => format!(
                        "Renamed {} → {}",
                        from.to_string_lossy(),
                        to.to_string_lossy()
                    ),
                    UiLanguage::Zh => format!(
                        "已重命名 {} → {}",
                        from.to_string_lossy(),
                        to.to_string_lossy()
                    ),
                })
            })();
            SftpJobResult::Msg(msg)
        });
    }

    fn spawn_mkdir(&mut self, handle: &SshSessionHandle, path: PathBuf, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.pending_audit = Some(("sftp.mkdir", path.to_string_lossy().into_owned()));
        let lang = crate::i18n::language(ctx);
        self.enqueue(handle, ctx, move |session| {
            let msg = (|| -> Result<String, String> {
                let client = SftpClient::new(session)?;
                client.mkdir(&path)?;
                Ok(match lang {
                    UiLanguage::En => format!("Created directory {}", path.to_string_lossy()),
                    UiLanguage::Zh => format!("已创建目录 {}", path.to_string_lossy()),
                })
            })();
            SftpJobResult::Msg(msg)
        });
    }

    fn spawn_remove(&mut self, handle: &SshSessionHandle, path: PathBuf, ctx: &egui::Context) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.pending_audit = Some(("sftp.delete", path.to_string_lossy().into_owned()));
        let lang = crate::i18n::language(ctx);
        self.enqueue(handle, ctx, move |session| {
            let msg = (|| -> Result<String, String> {
                let client = SftpClient::new(session)?;
                client.remove(&path)?;
                Ok(match lang {
                    UiLanguage::En => format!("Deleted {}", path.to_string_lossy()),
                    UiLanguage::Zh => format!("已删除 {}", path.to_string_lossy()),
                })
            })();
            SftpJobResult::Msg(msg)
        });
    }

    #[allow(dead_code)] // 兼容入口；拖放/工具栏走 request_upload_many
    fn spawn_upload_many(
        &mut self,
        handle: &SshSessionHandle,
        cwd: PathBuf,
        locals: Vec<PathBuf>,
        ctx: &egui::Context,
    ) {
        self.request_upload_many(handle, cwd, locals, ctx);
    }

    /// 右侧 SFTP 侧栏入口(`close_panel` 置为 true 时由宿主隐藏侧栏)
    #[inline]
    pub(crate) fn last_panel_slot_rect(&self) -> Option<egui::Rect> {
        self.last_panel_slot_rect
    }

    /// 取出待显示在底栏的状态文案(成功/失败)；失败项优先于成功项。
    pub fn take_pending_status(&mut self) -> (Option<String>, Option<String>) {
        (
            self.pending_status_ok.take(),
            self.pending_status_err.take(),
        )
    }

    /// 取出待显示的警告(与成功/失败分开，不互相覆盖)。
    pub fn take_pending_warning(&mut self) -> Option<String> {
        self.pending_status_warn.take()
    }

    pub fn take_pending_terminal_cmd(&mut self) -> Option<String> {
        self.pending_terminal_cmd.take()
    }

    pub fn take_pending_ssh_cta(
        &mut self,
    ) -> Option<crate::ui::chrome::RightDockSshGateAction> {
        self.pending_ssh_cta.take()
    }

    fn shell_cd_command(path: &Path) -> String {
        let raw = path.to_string_lossy().replace('\\', "/");
        let quoted = raw.replace('\'', "'\\''");
        format!("cd '{quoted}'")
    }

    fn queue_terminal_cd(&mut self, path: &Path) {
        self.pending_terminal_cmd = Some(Self::shell_cd_command(path));
    }

    pub fn show_side_panel(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        theme: &Theme,
        right_dock_outer_left: &mut Option<f32>,
        dock_col_w: f32,
    ) {
        let (def_w, min_w, max_w) = layout_util::right_dock_resize_bounds(dock_col_w);
        let panel = egui::Panel::right("sftp_browser_panel")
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

    /// Central 之后绘制 SFTP 前景正文(与 AI/监控一致，避免列壳层风格不一致)。
    pub fn show_foreground_panel(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        terminal: Option<&TerminalView>,
        audit: &AuditLogger,
        close_panel: &mut bool,
    ) {
        let screen = ctx.content_rect();
        let dock_inset = theme.spacing_right_dock_screen_inset();
        let Some(slot) = layout_util::right_dock_foreground_slot(
            self.last_panel_slot_rect,
            ctx,
            "sftp_browser_panel",
            layout_util::SidePanelProfile::Standard,
            None,
            dock_inset,
        ) else {
            return;
        };
        let geom = crate::ui::chrome::prepare_right_dock_foreground_geom(slot, screen, theme);
        let layer_id = crate::ui::chrome::right_dock_foreground_layer_id("mistterm_sftp_fg");
        crate::ui::chrome::paint_right_dock_foreground_shell(ctx, layer_id, geom.paint, theme);
        crate::ui::chrome::show_right_dock_foreground_body(
            "mistterm_sftp_fg",
            ctx,
            theme,
            &geom,
            layout_util::SidePanelProfile::Standard,
            |ui, body_w| {
                crate::ui::layout_util::with_split_pane_field_text_pad(ui, |ui| {
                    self.show_content(ui, ctx, theme, terminal, audit, close_panel, body_w);
                });
            },
        );
    }

    fn show_content(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &Theme,
        terminal: Option<&TerminalView>,
        audit: &AuditLogger,
        close_panel: &mut bool,
        body_w: f32,
    ) {
        self.poll_xfer_progress();
        self.poll_rx(audit, crate::i18n::language(ctx));
        self.poll_remote_edit();

        let content_w = layout_util::constrain_ui_to_right_dock_body(ui, body_w);

        let mut header_closed = false;
        let prev_gap_y = ui.spacing().item_spacing.y;
        ui.spacing_mut().item_spacing.y = 0.0;
        theme.frame_right_dock_header_band().show(ui, |ui| {
            ui.set_max_width(content_w);
            header_closed = crate::ui::chrome::dock_panel_title_close_with_help(
                ui,
                theme,
                crate::ui::icons::IconId::Folder,
                &crate::i18n::tr(ctx, "Files", "文件").to_string(),
                crate::i18n::tr(
                    ctx,
                    "Hide panel · reopen from Activity Rail or View menu",
                    "隐藏面板 · 可从活动栏或「视图」菜单再打开",
                ),
                crate::i18n::tr(
                    ctx,
                    "Tip: drag files to the other side to transfer.",
                    "提示：把文件拖到对侧即可传输。",
                ),
            );
        });
        if header_closed {
            if self.edit_dirty {
                self.pending_status_err = Some(
                    crate::i18n::tr(
                        ctx,
                        "You have unsaved remote edits. Upload or discard them before closing.",
                        "还有未回传的修改，请先上传或放弃后再关面板。",
                    )
                    .to_string(),
                );
            } else {
                *close_panel = true;
            }
        }
        crate::ui::chrome::right_dock_header_divider(ui, theme);
        ui.spacing_mut().item_spacing.y = prev_gap_y;

        let (ssh_ready, ssh_cta) = crate::ui::chrome::show_right_dock_ssh_gate(
            ui,
            theme,
            ctx,
            terminal,
            "Open a remote host session to browse remote files.",
            "请先打开一台远端主机会话，才能浏览远端文件。",
        );
        if ssh_cta != crate::ui::chrome::RightDockSshGateAction::None {
            self.pending_ssh_cta = Some(ssh_cta);
        }
        if !ssh_ready {
            if theme.uses_modern_palette() {
                ui.add_space(theme.spacing_dock_section_gap());
            }
            self.on_session_unavailable(crate::i18n::language(ctx));
            return;
        }
        let Some(t) = terminal else {
            if theme.uses_modern_palette() {
                ui.add_space(theme.spacing_dock_section_gap());
            }
            self.on_session_unavailable(crate::i18n::language(ctx));
            return;
        };

        let Some(handle) = t.sftp_session_for_ops() else {
            if theme.uses_modern_palette() {
                ui.add_space(theme.spacing_dock_section_gap());
            }
            self.on_session_unavailable(crate::i18n::language(ctx));
            ui.label(egui::RichText::new(crate::i18n::tr(ctx, "Session unavailable", "会话不可用")).color(theme.red_color()));
            return;
        };

        self.host_key = t.connection_server_text();
        if !self.busy && self.rx.is_none() {
            self.flush_deferred_transfers(&handle, ctx);
        }


        // 可变操作成功后自动刷新；否则处理「打开面板时首次加载」
        if self.pending_refresh_after_op && !self.busy && self.rx.is_none() {
            self.pending_refresh_after_op = false;
            self.refresh_local_list();
            self.spawn_list(&handle, self.cwd.clone(), ctx);
        } else if self.pending_auto_list && !self.busy && self.rx.is_none() {
            self.pending_auto_list = false;
            self.local_cwd = self.initial_local_dir(ctx, t);
            self.sync_local_path_from_cwd();
            self.refresh_local_list();
            self.spawn_list(&handle, self.cwd.clone(), ctx);
        }

        if !theme.uses_modern_palette() {
        if let Some(err) = &self.list_err {
            let msg = Self::localize_list_error(ctx, err);
            egui::Frame::NONE
                .fill(theme.color_subtle_inset_fill())
                .stroke(egui::Stroke::new(1.0, theme.red_a128()))
                .corner_radius(theme.radius_list_item())
                .inner_margin(egui::Margin::symmetric(theme.spacing_search_input_x() as i8, theme.spacing_search_input_y() as i8))
                .show(ui, |ui| {
                    Self::paint_list_error_label(ui, theme, &msg, false);
                    ui.horizontal(|ui| {
                        if crate::ui::chrome::panel_action_primary_icon_button(
                            ui,
                            theme,
                            crate::ui::icons::IconId::Refresh,
                            crate::i18n::tr(ui.ctx(), "Retry", "重试"),
                        )
                        .clicked()
                        {
                            self.list_err = None;
                            self.spawn_list(&handle, self.cwd.clone(), ctx);
                        }
                    });
                });
        }
        }

        ui.add_space(theme.spacing_sm());

        let (local_list_h, remote_list_h) = Self::split_file_list_heights(ui, theme);

        if self.diff.open {
            if let Some(action) = paint_dir_diff(ui, ctx, theme, &mut self.diff, self.busy) {
                self.handle_diff_ui_action(action, &handle, ctx);
            }
        } else if theme.uses_modern_palette() {
            self.paint_flux_workspace(ui, ctx, theme, &handle, content_w);
        } else {
        Self::paint_browser_section_frame(theme).show(ui, |ui| {
            layout_util::set_width_to_available(ui);
            ui.horizontal(|ui| {
                ui.label(crate::ui::chrome::rich_caption(
                    theme,
                    crate::i18n::tr(ui.ctx(), "Local", "本机"),
                ))
                .on_hover_text(crate::i18n::tr(
                    ctx,
                    "Click to select. Ctrl adds. Shift selects a range.",
                    "单击选择，Ctrl 加选，Shift 选一段。",
                ));
                ui.add_space(theme.spacing_sm());
                Self::paint_selection_chip(ui, theme, ctx, self.local_selected.len());
            });
            let local_path_id = egui::Id::unique("sftp_local_path");
            let home_hint = crate::platform::home_dir_display_hint();
            let go_lbl = crate::i18n::tr(ui.ctx(), "Go", "前往");
            let up_lbl = crate::i18n::tr(ui.ctx(), "Up", "上级");
            let refresh_lbl = crate::i18n::tr(ui.ctx(), "Refresh", "刷新");
            let browse_short = crate::i18n::tr(ui.ctx(), "Browse", "浏览");
            let browse_tip = crate::i18n::tr(ui.ctx(), "Browse…", "浏览…");
            let upload_lbl = crate::i18n::tr(ui.ctx(), "Upload", "上传");
            let upload_tip = crate::i18n::tr(
                ui.ctx(),
                "Upload selected item(s)",
                "上传所选本机项",
            );
            let can_upload = self.has_local_upload_selection();
            let mut jump_local: Option<PathBuf> = None;
            let up_ok = self.local_cwd.parent().is_some();
            let local_nav = [
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::ArrowEnter,
                    label: go_lbl,
                    enabled: true,
                    tooltip: go_lbl,
                },
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::ChevronUp,
                    label: up_lbl,
                    enabled: up_ok,
                    tooltip: up_lbl,
                },
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::Refresh,
                    label: refresh_lbl,
                    enabled: true,
                    tooltip: refresh_lbl,
                },
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::Folder,
                    label: browse_short,
                    enabled: true,
                    tooltip: browse_tip,
                },
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::Upload,
                    label: upload_lbl,
                    enabled: can_upload,
                    tooltip: upload_tip,
                },
            ];
            if theme.uses_modern_palette() {
                let _ = &local_nav;
                layout_util::set_width_to_available(ui);
                ui.horizontal(|ui| {
                    let path_w = (ui.available_width() - 96.0).max(80.0);
                    let _path_resp = crate::ui::chrome::form_singleline_field(
                        ui,
                        theme,
                        local_path_id,
                        &mut self.local_path_edit,
                        &home_hint,
                        path_w,
                        false,
                    );
                    self.paint_bookmark_row(
                        ui,
                        theme,
                        ctx,
                        true,
                        self.local_cwd.clone(),
                        &mut jump_local,
                    );
                });
                if ui.ctx().input(|i| i.key_pressed(egui::Key::Enter))
                    && ui.memory(|m| m.has_focus(local_path_id))
                {
                    self.try_navigate_local_path(ctx);
                }
                ui.horizontal(|ui| {
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::ChevronUp,
                        up_lbl,
                        up_ok,
                    ) {
                        if let Some(parent) = self.local_cwd.parent() {
                            self.local_cwd = parent.to_path_buf();
                            self.sync_local_path_from_cwd();
                            self.local_selected.clear();
                            self.refresh_local_list();
                        }
                    }
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Refresh,
                        refresh_lbl,
                        true,
                    ) {
                        self.refresh_local_list();
                    }
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Folder,
                        browse_tip,
                        true,
                    ) {
                        if let Some(dir) = FileDialog::new().pick_folder() {
                            self.local_cwd = dir;
                            self.sync_local_path_from_cwd();
                            self.local_selected.clear();
                            self.refresh_local_list();
                        }
                    }
                    ui.separator();
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Upload,
                        upload_tip,
                        can_upload,
                    ) {
                        self.upload_selected_local(&handle, ctx);
                    }
                    crate::ui::chrome::search_field(
                        ui,
                        theme,
                        egui::Id::unique("sftp_local_filter_toolbar"),
                        &mut self.local_filter,
                        crate::i18n::tr(ctx, "Filter by name", "按名字找"),
                        ui.available_width().max(48.0),
                    );
                });
            } else {
                let field_w = Self::dock_field_width(ui);
                let path_resp = crate::ui::chrome::form_singleline_field(
                    ui,
                    theme,
                    local_path_id,
                    &mut self.local_path_edit,
                    &home_hint,
                    field_w,
                    false,
                );
                if ui.ctx().input(|i| i.key_pressed(egui::Key::Enter))
                    && ui.memory(|m| m.has_focus(local_path_id))
                {
                    self.try_navigate_local_path(ctx);
                }
                let _path_resp = path_resp;
                ui.horizontal_wrapped(|ui| {
                    Self::begin_dock_row(ui);
                    ui.spacing_mut().item_spacing.x = theme.spacing_panel_gap();
                    if crate::ui::chrome::panel_action_button_with_icon_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::ArrowEnter,
                        go_lbl,
                        true,
                    )
                    .clicked()
                    {
                        self.try_navigate_local_path(ctx);
                    }
                    if crate::ui::chrome::panel_action_button_with_icon_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::ChevronUp,
                        up_lbl,
                        up_ok,
                    )
                    .clicked()
                    {
                        if let Some(parent) = self.local_cwd.parent() {
                            self.local_cwd = parent.to_path_buf();
                            self.sync_local_path_from_cwd();
                            self.refresh_local_list();
                        }
                    }
                    if crate::ui::chrome::panel_action_icon_button_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Refresh,
                        refresh_lbl,
                        true,
                    )
                    .clicked()
                    {
                        self.refresh_local_list();
                    }
                    if crate::ui::chrome::panel_action_icon_button_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Folder,
                        browse_tip,
                        true,
                    )
                    .clicked()
                    {
                        if let Some(dir) = FileDialog::new().pick_folder() {
                            self.local_cwd = dir;
                            self.sync_local_path_from_cwd();
                            self.refresh_local_list();
                        }
                    }
                    if crate::ui::chrome::panel_action_button_with_icon_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Upload,
                        upload_lbl,
                        can_upload,
                    )
                    .clicked()
                    {
                        self.upload_selected_local(&handle, ctx);
                    }
                });
                ui.add_space(theme.spacing_xs());
                self.paint_bookmark_row(
                    ui,
                    theme,
                    ctx,
                    true,
                    self.local_cwd.clone(),
                    &mut jump_local,
                );
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr(ctx, "Filter", "筛选"))
                            .small()
                            .color(theme.text_tertiary()),
                    );
                    crate::ui::chrome::search_field(
                        ui,
                        theme,
                        egui::Id::unique("sftp_local_filter_below"),
                        &mut self.local_filter,
                        crate::i18n::tr(ctx, "Name…", "文件名…"),
                        ui.available_width().max(80.0),
                    );
                });
            }
            if let Some(p) = jump_local.take() {
                if p.is_dir() {
                    self.local_cwd = p;
                    self.sync_local_path_from_cwd();
                    self.local_selected.clear();
                    self.refresh_local_list();
                } else {
                    self.pending_status_err = Some(
                        crate::i18n::tr(ctx, "Path is not a folder", "路径不是文件夹").to_string(),
                    );
                }
            }
            if self.tree_busy {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr(
                            ctx,
                            "Scanning files…",
                            "正在统计文件…",
                        ))
                        .small()
                        .color(theme.amber_color()),
                    );
                    if ui
                        .small_button(crate::i18n::tr(ctx, "Cancel", "取消"))
                        .clicked()
                    {
                        self.cancel_tree_collect();
                    }
                });
            }
            if let Some(err) = &self.local_list_err {
                let msg = Self::localize_local_list_error(ctx, err);
                Self::paint_list_error_label(ui, theme, &msg, true);
            }
            let mut enter_local: Option<PathBuf> = None;
            let local_block_h = local_list_h + theme.size_file_list_row_h();
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width().max(1.0), local_block_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
            Self::paint_file_list_viewport_frame(theme).show(ui, |ui| {
                layout_util::set_width_to_available(ui);
                let table_cols = FileTableCols::for_list_ui(ui, content_w);
                if paint_file_table_header(ui, theme, ctx, table_cols, &mut self.local_sort, "local") {
                    self.apply_local_sort();
                }
                egui::ScrollArea::vertical()
                    .id_salt("sftp_local_list")
                    .auto_shrink([false, false])
                    .max_height(local_list_h)
                    .show(ui, |ui| {
                        ui.visuals_mut().extreme_bg_color = theme.color_file_list_bg();
                        ui.set_max_width(table_cols.total);
                        let local_rows: Vec<LocalEntry> = self
                            .filtered_local_entries()
                            .into_iter()
                            .cloned()
                            .collect();
                        let ordered = local_rows.iter().map(|e| e.path.clone()).collect::<Vec<_>>();
                        let (ctrl, shift) = ui.ctx().input(|i| {
                            (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift)
                        });
                        for e in &local_rows {
                            let sel = self.local_selected.contains(&e.path);
                            let size_lbl =
                                if e.is_dir { "—".to_string() } else { e.size_human() };
                            let time_lbl = if table_cols.use_compact_mtime() {
                                format_file_mtime_compact(e.modified)
                            } else {
                                format_file_mtime(e.modified)
                            };
                            let kind = classify_file_kind(&e.name, e.is_dir);
                            let tip = file_row_tooltip(
                                &e.name,
                                &size_lbl,
                                &time_lbl,
                                &e.path.display().to_string(),
                            );
                            let resp = paint_file_table_row(
                                ui,
                                theme,
                                table_cols,
                                &e.name,
                                &size_lbl,
                                &time_lbl,
                                kind,
                                sel,
                                &tip,
                            );
                            if resp.double_clicked() && e.is_dir {
                                enter_local = Some(e.path.clone());
                            } else if resp.clicked() {
                                self.local_selected.apply_click(
                                    e.path.clone(),
                                    &ordered,
                                    ctrl,
                                    shift,
                                );
                            }
                            resp.context_menu(|ui| {
                                self.local_entry_context_menu(ui, theme, ctx, &handle, e);
                            });
                        }
                        Self::paint_list_blank_context(ui, table_cols.total, |ui| {
                            self.xfer_context_menu(ui, theme, ctx, &handle);
                        });
                    });
            });
            });
            if let Some(d) = enter_local {
                self.local_cwd = d;
                self.sync_local_path_from_cwd();
                self.local_selected.clear();
                self.refresh_local_list();
            }
        });

        ui.add_space(theme.spacing_sm());

        if self.edit_dirty {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "Local copy changed — upload to server?",
                        "本地文件已修改，是否上传？",
                    ))
                    .small()
                    .color(theme.amber_color()),
                );
                if ui
                    .small_button(crate::i18n::tr(ctx, "Upload", "上传"))
                    .clicked()
                {
                    self.request_edit_upload(&handle, ctx);
                }
                if ui
                    .small_button(crate::i18n::tr(ctx, "Discard", "放弃"))
                    .clicked()
                {
                    self.edit_dirty = false;
                    if let Some(session) = self.remote_edit.as_ref() {
                        if let Some(m) = std::fs::metadata(&session.local)
                            .ok()
                            .and_then(|x| x.modified().ok())
                        {
                            if let Some(s) = self.remote_edit.as_mut() {
                                s.local_mtime_at_open = Some(m);
                            }
                        }
                    }
                }
            });
        }
        if let Some((remote, local)) = self.pending_edit_conflict.take() {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "Remote file changed on server — overwrite anyway?",
                        "服务器上文件已变更，仍要覆盖？",
                    ))
                    .small()
                    .color(theme.red_color()),
                );
                if ui
                    .small_button(crate::i18n::tr(ctx, "Upload anyway", "仍上传"))
                    .clicked()
                {
                    self.deferred_upload_files.push((local, remote));
                }
            });
        }

        Self::paint_browser_section_frame(theme).show(ui, |ui| {
            layout_util::set_width_to_available(ui);
            ui.horizontal(|ui| {
                ui.label(crate::ui::chrome::rich_caption(
                    theme,
                    crate::i18n::tr(ui.ctx(), "Remote", "远端"),
                ))
                .on_hover_text(crate::i18n::tr(
                    ctx,
                    "Double-click a text file to edit it here, then send it back.",
                    "文本文件双击即可在本机改，改完再传回。",
                ));
                ui.add_space(theme.spacing_sm());
                Self::paint_selection_chip(ui, theme, ctx, self.remote_selected.len());
            });
            let remote_path_id = egui::Id::unique("sftp_path_edit");
            let remote_path_hint = crate::i18n::tr(ui.ctx(), "/home/user", "/home/user");
            let go_lbl = crate::i18n::tr(ui.ctx(), "Go", "前往");
            let up_lbl = crate::i18n::tr(ui.ctx(), "Up", "上级");
            let refresh_lbl = crate::i18n::tr(ui.ctx(), "Refresh", "刷新");
            let new_short = crate::i18n::tr(ui.ctx(), "New", "新建");
            let new_tip = crate::i18n::tr(ui.ctx(), "New folder", "新建目录");
            let download_lbl = crate::i18n::tr(ui.ctx(), "Download", "下载");
            let download_tip = crate::i18n::tr(
                ui.ctx(),
                "Download selected remote item(s)",
                "下载所选远端项",
            );
            let rename_lbl = crate::i18n::tr(ui.ctx(), "Rename", "重命名");
            let can_download = self.has_remote_download_selection();
            let can_rename = !self.busy && self.remote_selected.len() == 1;
            let mut jump_remote: Option<PathBuf> = None;
            let busy = !self.busy;
            let remote_nav = [
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::ArrowEnter,
                    label: go_lbl,
                    enabled: busy,
                    tooltip: go_lbl,
                },
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::ChevronUp,
                    label: up_lbl,
                    enabled: busy,
                    tooltip: up_lbl,
                },
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::Refresh,
                    label: refresh_lbl,
                    enabled: busy,
                    tooltip: refresh_lbl,
                },
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::Plus,
                    label: new_short,
                    enabled: busy,
                    tooltip: new_tip,
                },
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::Download,
                    label: download_lbl,
                    enabled: can_download,
                    tooltip: download_tip,
                },
                crate::ui::chrome::ButtonGroupAction {
                    icon: crate::ui::icons::IconId::SortName,
                    label: rename_lbl,
                    enabled: can_rename,
                    tooltip: rename_lbl,
                },
            ];
            if theme.uses_modern_palette() {
                let _ = &remote_nav;
                layout_util::set_width_to_available(ui);
                ui.horizontal(|ui| {
                    let path_w = (ui.available_width() - 96.0).max(80.0);
                    crate::ui::chrome::form_singleline_field(
                        ui,
                        theme,
                        remote_path_id,
                        &mut self.path_edit,
                        remote_path_hint,
                        path_w,
                        false,
                    );
                    self.paint_bookmark_row(
                        ui,
                        theme,
                        ctx,
                        false,
                        self.cwd.clone(),
                        &mut jump_remote,
                    );
                });
                if ui.ctx().input(|i| i.key_pressed(egui::Key::Enter))
                    && ui.memory(|m| m.has_focus(remote_path_id))
                {
                    self.try_spawn_list_from_path_edit(&handle, ctx);
                }
                let can_edit = self.remote_selected.len() == 1
                    && self.remote_selected.primary().is_some_and(|p| {
                        self.entries.iter().any(|e| &e.path == p && !e.is_dir)
                    });
                ui.horizontal(|ui| {
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::ChevronUp,
                        up_lbl,
                        busy,
                    ) {
                        self.spawn_list(&handle, Self::remote_parent_dir(&self.cwd), ctx);
                    }
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Refresh,
                        refresh_lbl,
                        busy,
                    ) {
                        self.spawn_list(&handle, self.cwd.clone(), ctx);
                    }
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Plus,
                        new_tip,
                        busy,
                    ) {
                        self.show_mkdir_dialog = true;
                    }
                    ui.separator();
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Download,
                        download_tip,
                        can_download,
                    ) {
                        self.download_selected_remote(&handle, ctx);
                    }
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::File,
                        crate::i18n::tr(
                            ctx,
                            "Download to a temp file and open",
                            "下载到临时文件并打开",
                        ),
                        can_edit && busy,
                    ) {
                        if let Some(p) = self.remote_selected.primary().cloned() {
                            if let Some(entry) = self.entries.iter().find(|e| e.path == p).cloned() {
                                self.request_open_remote_file(&handle, &entry, ctx);
                            }
                        }
                    }
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Key,
                        crate::i18n::tr(ctx, "Change permissions", "改权限"),
                        self.remote_selected.len() == 1 && busy,
                    ) {
                        if let Some(p) = self.remote_selected.primary() {
                            if let Some(entry) = self.entries.iter().find(|e| &e.path == p) {
                                self.chmod_octal = Self::permissions_display_to_octal(
                                    &entry.permissions,
                                )
                                .unwrap_or_else(|| "644".into());
                            }
                        }
                        self.chmod_recursive = false;
                        self.pending_chmod_recursive_confirm = false;
                        self.show_chmod_dialog = true;
                    }
                    if Self::quiet_icon(
                        ui,
                        theme,
                        crate::ui::icons::IconId::SortName,
                        rename_lbl,
                        can_rename,
                    ) {
                        self.begin_rename_selected();
                    }
                    crate::ui::chrome::search_field(
                        ui,
                        theme,
                        egui::Id::unique("sftp_remote_filter_toolbar"),
                        &mut self.remote_filter,
                        crate::i18n::tr(ctx, "Filter by name", "按名字找"),
                        ui.available_width().max(48.0),
                    );
                });
            } else {
                let remote_path_w = Self::dock_field_width(ui);
                crate::ui::chrome::form_singleline_field(
                    ui,
                    theme,
                    remote_path_id,
                    &mut self.path_edit,
                    remote_path_hint,
                    remote_path_w,
                    false,
                );
                ui.horizontal_wrapped(|ui| {
                    Self::begin_dock_row(ui);
                    ui.spacing_mut().item_spacing.x = theme.spacing_panel_gap();
                    if crate::ui::chrome::panel_action_button_with_icon_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::ArrowEnter,
                        go_lbl,
                        busy,
                    )
                    .clicked()
                    {
                        self.try_spawn_list_from_path_edit(&handle, ctx);
                    }
                    if crate::ui::chrome::panel_action_button_with_icon_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::ChevronUp,
                        up_lbl,
                        busy,
                    )
                    .clicked()
                    {
                        self.spawn_list(&handle, Self::remote_parent_dir(&self.cwd), ctx);
                    }
                    if crate::ui::chrome::panel_action_icon_button_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Refresh,
                        refresh_lbl,
                        busy,
                    )
                    .clicked()
                    {
                        self.spawn_list(&handle, self.cwd.clone(), ctx);
                    }
                    if crate::ui::chrome::panel_action_button_with_icon_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Plus,
                        new_tip,
                        busy,
                    )
                    .clicked()
                    {
                        self.show_mkdir_dialog = true;
                    }
                    if crate::ui::chrome::panel_action_button_with_icon_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Download,
                        download_lbl,
                        can_download,
                    )
                    .clicked()
                    {
                        self.download_selected_remote(&handle, ctx);
                    }
                    if crate::ui::chrome::panel_action_button_with_icon_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Search,
                        crate::i18n::tr(ctx, "Compare folders", "对比目录"),
                        busy,
                    )
                    .on_hover_text(crate::i18n::tr(
                        ctx,
                        "Compare local and remote folder differences",
                        "对比本机与远端目录差异",
                    ))
                    .clicked()
                    {
                        self.open_dir_diff(&handle, ctx);
                    }
                    if crate::ui::chrome::panel_action_button_with_icon_ex(
                        ui,
                        theme,
                        crate::ui::icons::IconId::SortName,
                        rename_lbl,
                        can_rename,
                    )
                    .clicked()
                    {
                        self.begin_rename_selected();
                    }
                });
                ui.add_space(theme.spacing_xs());
                self.paint_bookmark_row(
                    ui,
                    theme,
                    ctx,
                    false,
                    self.cwd.clone(),
                    &mut jump_remote,
                );
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr(ctx, "Filter", "筛选"))
                            .small()
                            .color(theme.text_tertiary()),
                    );
                    crate::ui::chrome::search_field(
                        ui,
                        theme,
                        egui::Id::unique("sftp_remote_filter_below"),
                        &mut self.remote_filter,
                        crate::i18n::tr(ctx, "Name…", "文件名…"),
                        ui.available_width().max(80.0),
                    );
                });
            }
            if let Some(p) = jump_remote.take() {
                self.spawn_list(&handle, p, ctx);
            }
            if self.tree_busy {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr(
                            ctx,
                            "Scanning files…",
                            "正在统计文件…",
                        ))
                        .small()
                        .color(theme.amber_color()),
                    );
                    if ui
                        .small_button(crate::i18n::tr(ctx, "Cancel", "取消"))
                        .clicked()
                    {
                        self.cancel_tree_collect();
                    }
                });
            }

            if let Some(prompt) = self.pending_delete.clone() {
                ui.horizontal(|ui| {
                    let label = match &prompt {
                        PendingDeletePrompt::One(p) => format!(
                            "{} {}",
                            crate::i18n::tr(ui.ctx(), "Delete?", "删除？"),
                            p.to_string_lossy()
                        ),
                        PendingDeletePrompt::Many(v) => format!(
                            "{} {} {}",
                            crate::i18n::tr(ui.ctx(), "Delete", "删除"),
                            v.len(),
                            crate::i18n::tr(ui.ctx(), "remote items?", "个远端项？")
                        ),
                    };
                    ui.label(egui::RichText::new(label).small());
                    if crate::ui::chrome::panel_action_primary_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Trash,
                        crate::i18n::tr(ui.ctx(), "Confirm", "确认"),
                    )
                    .clicked()
                    {
                        match self.pending_delete.take().unwrap() {
                            PendingDeletePrompt::One(path) => {
                                self.spawn_remove(&handle, path, ctx);
                            }
                            PendingDeletePrompt::Many(paths) => {
                                self.spawn_remove_many(&handle, paths, ctx);
                            }
                        }
                    }
                    if crate::ui::chrome::panel_action_icon_button(
                        ui,
                        theme,
                        crate::ui::icons::IconId::Cross,
                        crate::i18n::tr(ui.ctx(), "Cancel", "取消"),
                    )
                    .clicked()
                    {
                        self.pending_delete = None;
                    }
                });
            }
            if let Some(ow) = self.pending_overwrite.as_ref() {
                let (preview, source_size, dest_size, can_resume) = match ow {
                    PendingOverwrite::Upload {
                        remote,
                        source_size,
                        dest_size,
                        ..
                    } => (
                        remote.to_string_lossy().into_owned(),
                        *source_size,
                        *dest_size,
                        *dest_size > 0 && *dest_size < *source_size,
                    ),
                    PendingOverwrite::Download {
                        local,
                        source_size,
                        dest_size,
                        ..
                    } => (
                        local.to_string_lossy().into_owned(),
                        *source_size,
                        *dest_size,
                        *dest_size > 0 && *dest_size < *source_size,
                    ),
                    PendingOverwrite::UploadMany { conflict_names, .. } => {
                        let n = conflict_names.len();
                        let sample = conflict_names
                            .iter()
                            .take(3)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ");
                        let preview = if n > 3 {
                            format!("{sample}… (+{})", n - 3)
                        } else {
                            sample
                        };
                        (preview, 0, 0, false)
                    }
                };
                ui.vertical(|ui| {
                    let label = if source_size > 0 || dest_size > 0 {
                        format!(
                            "{} {}  ({} → {})",
                            crate::i18n::tr(ui.ctx(), "Target exists:", "目标已存在:"),
                            preview,
                            format_bytes(dest_size),
                            format_bytes(source_size),
                        )
                    } else {
                        format!(
                            "{} {}",
                            crate::i18n::tr(ui.ctx(), "Target exists:", "目标已存在:"),
                            preview
                        )
                    };
                    ui.label(
                        egui::RichText::new(label)
                            .small()
                            .color(theme.amber_color()),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if can_resume
                            && ui
                                .small_button(crate::i18n::tr(ui.ctx(), "Resume", "续传"))
                                .clicked()
                        {
                            self.confirm_overwrite_with_mode(
                                &handle,
                                ctx,
                                WriteMode::Resume,
                                None,
                            );
                        }
                        if can_resume
                            && ui
                                .small_button(crate::i18n::tr(ui.ctx(), "Resume all", "全部续传"))
                                .clicked()
                        {
                            self.confirm_overwrite_with_mode(
                                &handle,
                                ctx,
                                WriteMode::Resume,
                                Some(OverwritePolicy::ResumeAll),
                            );
                        }
                        if ui
                            .small_button(crate::i18n::tr(ui.ctx(), "Overwrite", "覆盖"))
                            .clicked()
                        {
                            self.confirm_overwrite_with_mode(
                                &handle,
                                ctx,
                                WriteMode::Overwrite,
                                None,
                            );
                        }
                        if ui
                            .small_button(crate::i18n::tr(ui.ctx(), "Overwrite all", "全部覆盖"))
                            .clicked()
                        {
                            self.confirm_overwrite_with_mode(
                                &handle,
                                ctx,
                                WriteMode::Overwrite,
                                Some(OverwritePolicy::OverwriteAll),
                            );
                        }
                        if ui
                            .small_button(crate::i18n::tr(
                                ui.ctx(),
                                "Overwrite if newer",
                                "仅当更新时覆盖",
                            ))
                            .clicked()
                        {
                            // 单次先覆盖；并把后续冲突策略设为「源更新才覆盖」。
                            self.confirm_overwrite_with_mode(
                                &handle,
                                ctx,
                                WriteMode::Overwrite,
                                Some(OverwritePolicy::IfNewerAll),
                            );
                        }
                        if ui
                            .small_button(crate::i18n::tr(ui.ctx(), "Skip", "跳过"))
                            .clicked()
                        {
                            self.skip_pending_overwrite(&handle, ctx, None);
                        }
                        if ui
                            .small_button(crate::i18n::tr(ui.ctx(), "Skip all", "全部跳过"))
                            .clicked()
                        {
                            self.skip_pending_overwrite(
                                &handle,
                                ctx,
                                Some(OverwritePolicy::SkipAll),
                            );
                        }
                        if ui
                            .small_button(crate::i18n::tr(ui.ctx(), "Cancel", "取消"))
                            .clicked()
                        {
                            self.pending_overwrite = None;
                        }
                    });
                });
            }
            let mut enter_remote: Option<PathBuf> = None;
            let remote_block_h = remote_list_h + theme.size_file_list_row_h();
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width().max(1.0), remote_block_h),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
            Self::paint_file_list_viewport_frame(theme).show(ui, |ui| {
                layout_util::set_width_to_available(ui);
                let table_cols = FileTableCols::for_list_ui(ui, content_w);
                if paint_file_table_header(ui, theme, ctx, table_cols, &mut self.remote_sort, "remote") {
                    self.apply_remote_sort();
                }
                egui::ScrollArea::vertical()
                    .id_salt("sftp_remote_list")
                    .auto_shrink([false, false])
                    .max_height(remote_list_h)
                    .show(ui, |ui| {
                        ui.visuals_mut().extreme_bg_color = theme.color_file_list_bg();
                        ui.set_max_width(table_cols.total);
                        let has_dropped =
                            !ui.ctx().input(|i| i.raw.dropped_files.is_empty());
                        let is_hovering = ui.ctx().input(|i| {
                            i.pointer
                                .hover_pos()
                                .map_or(false, |pos| ui.clip_rect().contains(pos))
                        });
                        if has_dropped && is_hovering {
                            let files: Vec<PathBuf> = ui.ctx().input(|i| {
                                i.raw
                                    .dropped_files
                                    .iter()
                                    .map(|f| f.path().to_path_buf())
                                    .collect()
                            });
                            if !files.is_empty() {
                                self.request_upload_many(&handle, self.cwd.clone(), files, ctx);
                            }
                        } else if ui.ctx().input(|i| {
                            i.raw.dropped_files.is_empty() && !i.raw.hovered_files.is_empty()
                        }) && is_hovering
                        {
                            ui.painter().rect_filled(
                                ui.clip_rect(),
                                0.0,
                                theme.color_sftp_row_hover(),
                            );
                            ui.painter().text(
                                ui.clip_rect().center(),
                                egui::Align2::CENTER_CENTER,
                                crate::i18n::tr(ui.ctx(), "Drop to upload", "拖入以上传"),
                                egui::FontId::proportional(theme.font_size_body()),
                                theme.text_primary(),
                            );
                        }
                        let remote_rows: Vec<SftpEntry> = self
                            .filtered_remote_entries()
                            .into_iter()
                            .cloned()
                            .collect();
                        let ordered =
                            remote_rows.iter().map(|e| e.path.clone()).collect::<Vec<_>>();
                        let (ctrl, shift) = ui.ctx().input(|i| {
                            (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift)
                        });
                        for e in &remote_rows {
                            let sel = self.remote_selected.contains(&e.path);
                            let size_lbl =
                                if e.is_dir { "—".to_string() } else { e.size_human() };
                            let time_lbl = if table_cols.use_compact_mtime() {
                                format_file_mtime_compact(e.modified)
                            } else {
                                format_file_mtime(e.modified)
                            };
                            let kind = classify_file_kind(&e.name, e.is_dir);
                            let extra = format!("{}  {}", e.path.to_string_lossy(), e.permissions);
                            let tip = file_row_tooltip(&e.name, &size_lbl, &time_lbl, &extra);
                            let resp = paint_file_table_row(
                                ui,
                                theme,
                                table_cols,
                                &e.name,
                                &size_lbl,
                                &time_lbl,
                                kind,
                                sel,
                                &tip,
                            );
                            if resp.double_clicked() {
                                if e.is_dir {
                                    enter_remote = Some(e.path.clone());
                                } else {
                                    self.request_open_remote_file(&handle, e, ctx);
                                }
                            } else if resp.clicked() {
                                self.remote_selected.apply_click(
                                    e.path.clone(),
                                    &ordered,
                                    ctrl,
                                    shift,
                                );
                            }
                            resp.context_menu(|ui| {
                                self.remote_row_context_menu(ui, theme, ctx, &handle, e);
                            });
                        }
                        Self::paint_list_blank_context(ui, table_cols.total, |ui| {
                            self.xfer_context_menu(ui, theme, ctx, &handle);
                        });
                    });
            });
            });
            if let Some(d) = enter_remote {
                self.spawn_list(&handle, d, ctx);
            }
        });
        }

        self.paint_large_open_prompt(ui, ctx, theme, &handle);

        self.show_mkdir_dialog_ui(ctx, theme, &handle);
        self.show_rename_dialog_ui(ctx, theme, &handle);
        self.show_chmod_dialog_ui(ctx, theme, &handle);

        if !self.busy && self.rx.is_none() {
            self.kick_xfer_queue(&handle, ctx);
        }

        // #312 的拖拽传输提示已收进标题行「?」，不再占正文一行。

        let strip_action = paint_xfer_strip(
            ui,
            theme,
            ctx,
            &mut self.xfer,
            &self.host_key,
            &self.cwd.display().to_string(),
            &self.local_cwd.display().to_string(),
            &mut self.flux_details_open,
            self.list_err.is_some(),
        );
        self.handle_xfer_strip_action(strip_action, &handle, ctx);

        if self.busy && self.xfer.active_id().is_none() {
            ui.add_space(theme.spacing_panel_gap());
            ui.label(
                egui::RichText::new(crate::i18n::tr(
                    ui.ctx(),
                    "SFTP busy…",
                    "SFTP 处理中…",
                ))
                .small()
                .color(theme.text_tertiary()),
            );
        }
    }

    fn paint_flux_workspace(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &Theme,
        handle: &SshSessionHandle,
        content_w: f32,
    ) {
        // #250：顶部明确「上传」「下载」「对比目录」，小白不用猜图标。
        // #456：默认宽度（约 320px）下英文「Compare folders」在单行 horizontal 里会被
        // 面板裁成「Compare fo」。按钮本身按完整标签量宽，不收缩；放不下就换行，
        // 保留完整可点标签，不改成无说明的纯图标，也不改 #441/#446 四按钮工具栏。
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = theme.spacing_panel_gap();
            ui.spacing_mut().item_spacing.y = 2.0;
            let remote_ready = self.list_err.is_none();
            let can_upload = remote_ready && self.has_local_upload_selection();
            let can_download = remote_ready && self.has_remote_download_selection();
            let can_compare = remote_ready && !self.busy;
            let upload_resp = crate::ui::chrome::panel_action_button_with_icon_ex(
                ui,
                theme,
                crate::ui::icons::IconId::Upload,
                crate::i18n::tr(ctx, "Upload", "上传"),
                can_upload,
            );
            let upload_resp = if can_upload {
                upload_resp.on_hover_text(crate::i18n::tr(
                    ctx,
                    "Upload selected local item(s) to the remote folder",
                    "把所选本机项上传到远端目录",
                ))
            } else {
                let reason = if !remote_ready {
                    crate::i18n::tr(
                        ctx,
                        "Remote SFTP unavailable — fix the error above first",
                        "远端 SFTP 不可用，请先处理上方错误",
                    )
                } else {
                    crate::i18n::tr(
                        ctx,
                        "Select local file(s) to upload first",
                        "先在本机列表勾选要上传的文件",
                    )
                };
                crate::ui::chrome::disabled_action_with_reason(upload_resp, false, reason)
            };
            if upload_resp.clicked() && can_upload {
                self.upload_selected_local(handle, ctx);
            }
            let download_resp = crate::ui::chrome::panel_action_button_with_icon_ex(
                ui,
                theme,
                crate::ui::icons::IconId::Download,
                crate::i18n::tr(ctx, "Download", "下载"),
                can_download,
            );
            let download_resp = if can_download {
                download_resp.on_hover_text(crate::i18n::tr(
                    ctx,
                    "Download selected remote item(s) to the local folder",
                    "把所选远端项下载到本机目录",
                ))
            } else {
                let reason = if !remote_ready {
                    crate::i18n::tr(
                        ctx,
                        "Remote SFTP unavailable — fix the error above first",
                        "远端 SFTP 不可用，请先处理上方错误",
                    )
                } else {
                    crate::i18n::tr(
                        ctx,
                        "Select remote file(s) to download first",
                        "先在远端列表勾选要下载的文件",
                    )
                };
                crate::ui::chrome::disabled_action_with_reason(download_resp, false, reason)
            };
            if download_resp.clicked() && can_download {
                self.download_selected_remote(handle, ctx);
            }
            let compare_resp = crate::ui::chrome::panel_action_button_with_icon_ex(
                ui,
                theme,
                crate::ui::icons::IconId::Search,
                crate::i18n::tr(ctx, "Compare folders", "对比目录"),
                can_compare,
            );
            let compare_resp = if can_compare {
                compare_resp.on_hover_text(crate::i18n::tr(
                    ctx,
                    "Compare local and remote folder differences",
                    "对比本机与远端目录差异",
                ))
            } else {
                crate::ui::chrome::disabled_action_with_reason(
                    compare_resp,
                    false,
                    crate::i18n::tr(
                        ctx,
                        "Another file operation is running, try again when it finishes",
                        "正在执行其他文件操作，完成后再对比",
                    ),
                )
            };
            if compare_resp.clicked() && can_compare {
                self.open_dir_diff(handle, ctx);
            }
        });
        let avail_h = ui.available_height().max(160.0);
        let reserve = if self.pending_overwrite.is_some()
            || self.pending_delete.is_some()
            || self.pending_large_open.is_some()
            || self.edit_dirty
            || self.pending_edit_conflict.is_some()
        {
            96.0
        } else {
            8.0
        };
        let panes_h = (avail_h - reserve - FLUX_XFER_STRIP_RESERVE).max(140.0);
        let gap = 1.0;
        // #462：两栏 + 中缝必须正好铺满 content_w。旧写法两栏各取
        // (content_w-gap)/2，窄中会留下半像素舍入缝，宽面板右侧还会多出
        // 一条细竖缝（右栏终点 < 面板右缘）。右栏吃掉全部剩余宽度。
        // #540：侧栏内容区已有 16px 左右内边，分栏先扣掉再在栏内使用 16px，避免叠成 32px。
        let dock_pad = theme.spacing_right_dock_pad_x() as i8;
        crate::ui::layout_util::show_split_row_bleed(
            ui,
            egui::Margin {
                left: dock_pad,
                right: dock_pad,
                top: 0,
                bottom: 0,
            },
            |ui| {
                let row_w = ui.available_width().max(content_w);
                let (left_w, right_w) = Self::flux_pane_widths(row_w, gap);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.allocate_ui_with_layout(
                        egui::vec2(left_w, panes_h),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            ui.set_width(left_w);
                            ui.push_id("sftp_flux_local", |ui| {
                                self.paint_flux_local_pane(ui, ctx, theme, handle, panes_h);
                            });
                        },
                    );
                    let (div, _) = ui.allocate_exact_size(egui::vec2(gap, panes_h), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(div, 0.0, theme.color_split_pane_divider());
                    ui.allocate_ui_with_layout(
                        egui::vec2(right_w, panes_h),
                        egui::Layout::top_down(egui::Align::LEFT),
                        |ui| {
                            ui.set_width(right_w);
                            ui.push_id("sftp_flux_remote", |ui| {
                                self.paint_flux_remote_pane(ui, ctx, theme, handle, panes_h);
                            });
                        },
                    );
                });
            },
        );
        self.paint_flux_prompts(ui, ctx, theme, handle);
    }

    /// #456：顶栏三个动作按钮（上传 / 下载 / 对比目录）在 `avail_w` 内能否排成一行。
    /// 排不下时应换行，而不是裁切第三个按钮的标签。
    #[cfg(test)]
    fn flux_action_row_fits_one_line(
        avail_w: f32,
        upload_w: f32,
        download_w: f32,
        compare_w: f32,
        gap: f32,
    ) -> bool {
        upload_w + gap + download_w + gap + compare_w <= avail_w
    }

    /// #462：本机/远端两栏 + 中缝须铺满面板正文宽，右缘不留细竖缝。
    fn flux_pane_widths(content_w: f32, gap: f32) -> (f32, f32) {
        let left = ((content_w - gap) * 0.5).max(96.0);
        let right = (content_w - left - gap).max(96.0);
        (left, right)
    }

    fn clip_flux_pane(ui: &mut egui::Ui) -> f32 {
        let mut w = ui.available_width().min(ui.max_rect().width());
        if !w.is_finite() || w < 48.0 {
            w = 320.0;
        }
        w = w.clamp(96.0, 2000.0);
        let rect = egui::Rect::from_min_size(
            ui.max_rect().min,
            egui::vec2(w, ui.max_rect().height().max(1.0)),
        );
        ui.set_clip_rect(rect);
        ui.set_max_width(w);
        w
    }

    fn flux_tool_row(ui: &mut egui::Ui, theme: &Theme, add: impl FnOnce(&mut egui::Ui)) {
        // #441：默认宽度下标签必须完整可见。用换行布局代替固定单行裁切：
        // 按钮放不下时自动折到第二行，而不是把标签截成残字；只有面板窄到
        // 连单个带标签按钮都放不下时才由调用方降级图标-only（hover 保留全称）。
        //
        // #446（Linux 命中修复）：换行后容器真实高度在**本轮**才知道（初次布局
        // 按 interact_size.y 占位，下一轮才长到两行高）。此前子 Ui 的
        // WidgetRect 停在第一行高度，后续帧里指针落在第二行按钮上时，
        // egui 的 hit-test 会把「完全覆盖命中的更高层容器」判成遮挡而丢弃
        // 按钮命中，点击就落到了第一行。这里把上一轮量出的真实高度显式
        // allocate 掉（`Sense::hover`，只挡悬停不抢点击），保证容器
        // WidgetRect 与第二行按钮互不遮挡；同一 Ui 内后续兄弟项也不再
        // 叠进同一块矩形。度量的 key 含按钮布局 salt，布局变化即重算。
        //
        // #462：上面那块占位必须与按钮**同处一行**，不能先空占一段再把
        // 工具条画在下面——否则路径行与工具栏之间会多出一整条空白带。
        // 这里按上一轮量出的高度只 allocate 一次，随后把真正绘制塞进同一块
        // rect 的子 Ui，既保留 #446 的命中语义，又不额外吃垂直空间。
        let w = ui.available_width().min(ui.max_rect().width()).clamp(48.0, 2000.0);
        let row_key = egui::Id::new("sftp_flux_tool_row").with(w as u32);
        let measured_h = ui
            .ctx()
            .data(|d| d.get_temp::<f32>(row_key))
            .unwrap_or(theme.size_control_btn_h() + 4.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, measured_h), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 0.0, theme.color_sftp_bar_fill());
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            egui::Stroke::new(1.0, theme.border.to_color32()),
        );
        // 在**同一块** rect 内做真正的换行绘制：后续帧指针落在第二行按钮上
        // 时，容器 WidgetRect 已覆盖整条工具条，不会被判成被更高层容器遮挡。
        // 子 Ui 的高给足，避免首帧量两行时被上一帧的单行 rect 截住；
        // 真正参与布局/命中占位的仍只有上面那块 measured_h 矩形。
        let measure_rect = egui::Rect::from_min_size(
            rect.min,
            egui::vec2(rect.width(), rect.height().max(200.0)),
        );
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(measure_rect)
                .layout(egui::Layout::top_down(egui::Align::LEFT)),
        );
        child.set_clip_rect(measure_rect);
        child.spacing_mut().item_spacing.x = 4.0;
        child.spacing_mut().item_spacing.y = 2.0;
        let wrapped = child.horizontal_wrapped(|ui| add(ui));
        let real_h = (wrapped.response.rect.height() + 2.0).max(1.0);
        if (real_h - measured_h).abs() > 0.5 {
            ui.ctx()
                .data_mut(|d| d.insert_temp(row_key, real_h));
        }
    }

    fn paint_flux_head_bar(
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        title: &str,
        selected_n: usize,
        path: &Path,
        scroll_id: &str,
        editing: &mut bool,
        path_edit: &mut String,
        edit_id: egui::Id,
        edit_hint: &str,
    ) -> Option<PathBuf> {
        let w = ui.max_rect().width().clamp(48.0, 2000.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 36.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 0.0, theme.color_sftp_bar_fill());
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            egui::Stroke::new(1.0, theme.border.to_color32()),
        );
        let title_font = egui::FontId::proportional(theme.font_size_caption());
        let title_galley = ui.ctx().fonts_mut(|f| {
            f.layout_no_wrap(title.to_string(), title_font, theme.text_tertiary())
        });
        let title_y = rect.center().y - title_galley.size().y * 0.5;
        ui.painter().galley(
            egui::pos2(rect.left(), title_y),
            title_galley.clone(),
            theme.text_primary(),
        );
        let mut path_left = rect.left() + title_galley.size().x + 12.0;
        if selected_n > 0 {
            let sel = format!(
                "{} {selected_n}",
                crate::i18n::tr(ctx, "Selected", "已选")
            );
            let sel_galley = ui.ctx().fonts_mut(|f| {
                f.layout_no_wrap(sel, egui::FontId::proportional(theme.font_size_caption()), theme.accent_color())
            });
            let sel_y = rect.center().y - sel_galley.size().y * 0.5;
            ui.painter().galley(
                egui::pos2(path_left, sel_y),
                sel_galley.clone(),
                theme.accent_color(),
            );
            path_left += sel_galley.size().x + 10.0;
        }
        let path_rect = egui::Rect::from_min_max(
            egui::pos2(path_left, rect.top()),
            egui::pos2(rect.right() - 8.0, rect.bottom()),
        );
        if path_rect.width() < 24.0 {
            return None;
        }
        if *editing {
            let mut child =
                ui.new_child(egui::UiBuilder::new().max_rect(path_rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
            crate::ui::chrome::form_singleline_field(
                &mut child,
                theme,
                edit_id,
                path_edit,
                edit_hint,
                path_rect.width(),
                false,
            );
            None
        } else {
            Self::paint_flux_crumbs(ui, theme, ctx, path, scroll_id, editing, path_rect)
        }
    }

    fn paint_flux_filter_bar(
        ui: &mut egui::Ui,
        theme: &Theme,
        id: egui::Id,
        text: &mut String,
        hint: &str,
        width: f32,
    ) {
        let w = width.clamp(48.0, 2000.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 36.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 0.0, theme.color_sftp_bar_fill());
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            egui::Stroke::new(1.0, theme.border.to_color32()),
        );
        let inner = rect.shrink2(egui::vec2(8.0, 4.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
        crate::ui::chrome::search_field(&mut child, theme, id, text, hint, inner.width());
    }

    fn paint_flux_crumbs(
        ui: &mut egui::Ui,
        theme: &Theme,
        ctx: &egui::Context,
        path: &Path,
        scroll_id: &str,
        editing: &mut bool,
        rect: egui::Rect,
    ) -> Option<PathBuf> {
        let _ = ui.allocate_rect(rect, egui::Sense::hover());
        if ui.interact(rect, ui.scope_id().with(scroll_id), egui::Sense::click()).double_clicked() {
            *editing = true;
        }
        let response = ui.interact(rect, ui.scope_id().with((scroll_id, "path")), egui::Sense::click());
        let crumbs = sftp_file_table::path_crumbs(path);
        let mono = egui::FontId::monospace(theme.font_size_caption());
        let color = theme.text_secondary();
        let parts = sftp_file_table::crumb_display_parts(&crumbs);
        let mut start = 0usize;
        let width_of = |ui: &egui::Ui, from: usize| -> f32 {
            let text: String = parts.iter().skip(from).map(|(s, _, _)| s.as_str()).collect();
            let prefix = if from > 0 { "…/" } else { "" };
            ui.ctx().fonts_mut(|f| {
                f.layout_no_wrap(
                    format!("{prefix}{text}"),
                    mono.clone(),
                    color,
                )
                .size()
                .x
            })
        };
        while start + 1 < parts.len() && width_of(ui, start) > rect.width() - 4.0 {
            start += 1;
        }
        let start = sftp_file_table::skip_leading_separator(&parts, start);
        let mut hits: Vec<(egui::Rect, PathBuf, bool)> = Vec::new();
        let mut x = rect.left() + 2.0;
        if start > 0 {
            let galley = ui.ctx().fonts_mut(|f| {
                f.layout_no_wrap("…/".to_string(), mono.clone(), theme.text_tertiary())
            });
            let w = galley.size().x;
            ui.painter().galley(
                egui::pos2(x, rect.center().y - galley.size().y * 0.5),
                galley,
                theme.text_tertiary(),
            );
            x += w;
        }
        for part in parts.iter().skip(start) {
            let (label, dest, current) = part;
            let separator = sftp_file_table::is_crumb_separator(part);
            let text_color = if *current {
                theme.text_primary()
            } else if separator {
                theme.text_tertiary()
            } else {
                theme.text_secondary()
            };
            let galley = ui.ctx().fonts_mut(|f| f.layout_no_wrap(label.clone(), mono.clone(), text_color));
            let w = galley.size().x;
            let top = rect.center().y - galley.size().y * 0.5;
            ui.painter().galley(egui::pos2(x, top), galley, egui::Color32::WHITE);
            if !separator {
                hits.push((
                    egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(w, rect.height())),
                    dest.clone(),
                    *current,
                ));
            }
            x += w;
        }
        let response = response.on_hover_text(crate::i18n::tr(
            ctx,
            "Double-click to type a path",
            "双击后输入路径",
        ));
        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                for (hit, dest, current) in &hits {
                    if hit.contains(pos) && !current {
                        let _ = scroll_id;
                        return Some(dest.clone());
                    }
                }
            }
        }
        None
    }

    fn paint_flux_local_pane(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &Theme,
        handle: &SshSessionHandle,
        pane_h: f32,
    ) {
        let _ = pane_h;
        ui.spacing_mut().item_spacing.y = 0.0;
        crate::ui::chrome::fill_split_pane(ui, theme, true);
        let _ = Self::clip_flux_pane(ui);
        crate::ui::layout_util::show_split_pane_content(ui, |ui| {
            self.paint_flux_local_pane_body(ui, ctx, theme, handle, pane_h);
        });
    }

    fn paint_flux_local_pane_body(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &Theme,
        handle: &SshSessionHandle,
        pane_h: f32,
    ) {
        let pane_w = ui.available_width().min(ui.max_rect().width()).clamp(48.0, 2000.0);
        let local_cwd = self.local_cwd.clone();
        let local_hint = crate::platform::home_dir_display_hint();
        let local_edit_id = egui::Id::unique("sftp_flux_local_path");
        let mut jump_local = Self::paint_flux_head_bar(
            ui,
            theme,
            ctx,
            crate::i18n::tr(ctx, "Local", "本机"),
            self.local_selected.len(),
            &local_cwd,
            "sftp_flux_local_crumbs",
            &mut self.local_path_editing,
            &mut self.local_path_edit,
            local_edit_id,
            &local_hint,
        );
        if self.local_path_editing {
            if ui.ctx().input(|i| i.key_pressed(egui::Key::Enter))
                && ui.memory(|m| m.has_focus(local_edit_id))
            {
                self.local_path_editing = false;
                self.try_navigate_local_path(ctx);
            }
            if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                self.local_path_editing = false;
                self.sync_local_path_from_cwd();
            }
        }
        let up_ok = self.local_cwd.parent().is_some();
        let can_upload = self.has_local_upload_selection();
        Self::flux_tool_row(ui, theme, |ui| {
            // #441：按当前语言的可见标签实量（不写死中文、不拿 tip 量宽）。
            let up_label = crate::i18n::tr(ctx, "Up", "上级");
            let refresh_label = crate::i18n::tr(ctx, "Refresh", "刷新");
            let browse_label = crate::i18n::tr(ctx, "Browse", "浏览");
            let upload_label = crate::i18n::tr(ctx, "Upload", "上传");
            let local_compact = Self::flux_row_compact(
                ui,
                theme,
                &[up_label, refresh_label, browse_label, upload_label],
            );
            if Self::flux_action_compact(
                ui,
                theme,
                crate::ui::icons::IconId::ChevronUp,
                up_label,
                crate::i18n::tr(ctx, "Up", "上级"),
                up_ok,
                local_compact,
            ) {
                if let Some(parent) = self.local_cwd.parent() {
                    self.local_cwd = parent.to_path_buf();
                    self.sync_local_path_from_cwd();
                    self.local_selected.clear();
                    self.refresh_local_list();
                }
            }
            if Self::flux_action_compact(
                ui,
                theme,
                crate::ui::icons::IconId::Refresh,
                refresh_label,
                crate::i18n::tr(ctx, "Refresh", "刷新"),
                true,
                local_compact,
            ) {
                self.refresh_local_list();
            }
            if Self::flux_action_compact(
                ui,
                theme,
                crate::ui::icons::IconId::Folder,
                browse_label,
                crate::i18n::tr(ctx, "Browse…", "浏览…"),
                true,
                local_compact,
            ) {
                if let Some(dir) = FileDialog::new().pick_folder() {
                    self.local_cwd = dir;
                    self.sync_local_path_from_cwd();
                    self.local_selected.clear();
                    self.refresh_local_list();
                }
            }
            if Self::flux_action_compact(
                ui,
                theme,
                crate::ui::icons::IconId::Upload,
                upload_label,
                crate::i18n::tr(ctx, "Upload selected item(s)", "上传所选"),
                can_upload,
                local_compact,
            ) {
                self.upload_selected_local(handle, ctx);
            }
            self.paint_bookmark_row(ui, theme, ctx, true, self.local_cwd.clone(), &mut jump_local);
        });
        Self::paint_flux_filter_bar(
            ui,
            theme,
            egui::Id::unique("sftp_flux_local_filter"),
            &mut self.local_filter,
            crate::i18n::tr(ctx, "Filter by name", "按名字找"),
            pane_w,
        );
        if let Some(p) = jump_local.take() {
            if p.is_dir() {
                self.local_cwd = p;
                self.sync_local_path_from_cwd();
                self.local_selected.clear();
                self.refresh_local_list();
            }
        }
        let cols_w = ui.available_width().max(80.0);
        let table_cols = FileTableCols::for_width(cols_w);
        if paint_file_table_header(ui, theme, ctx, table_cols, &mut self.local_sort, "local") {
            self.apply_local_sort();
        }
        let list_h = ui.available_height().max(72.0);
        let mut enter_local: Option<PathBuf> = None;
        ui.visuals_mut().extreme_bg_color = theme.color_split_nav_fill();
        egui::ScrollArea::vertical()
            .id_salt("sftp_flux_local_list")
            .auto_shrink([false, false])
            .max_height(list_h)
            .show(ui, |ui| {
                ui.set_max_width(table_cols.total);
                let local_rows: Vec<LocalEntry> =
                    self.filtered_local_entries().into_iter().cloned().collect();
                let ordered = local_rows.iter().map(|e| e.path.clone()).collect::<Vec<_>>();
                let (ctrl, shift) = ui.ctx().input(|i| {
                    (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift)
                });
                for e in &local_rows {
                    let sel = self.local_selected.contains(&e.path);
                    let size_lbl = if e.is_dir {
                        "—".to_string()
                    } else {
                        e.size_human()
                    };
                    let time_lbl = if table_cols.use_compact_mtime() {
                        format_file_mtime_compact(e.modified)
                    } else {
                        format_file_mtime(e.modified)
                    };
                    let tip = file_row_tooltip(
                        &e.name,
                        &size_lbl,
                        &time_lbl,
                        &e.path.display().to_string(),
                    );
                    let resp = paint_file_table_row(
                        ui,
                        theme,
                        table_cols,
                        &e.name,
                        &size_lbl,
                        &time_lbl,
                        classify_file_kind(&e.name, e.is_dir),
                        sel,
                        &tip,
                    );
                    if resp.double_clicked() && e.is_dir {
                        enter_local = Some(e.path.clone());
                    } else if resp.clicked() {
                        self.local_selected
                            .apply_click(e.path.clone(), &ordered, ctrl, shift);
                    }
                    resp.context_menu(|ui| {
                        self.local_entry_context_menu(ui, theme, ctx, handle, e);
                    });
                }
            });
        if let Some(d) = enter_local {
            self.local_cwd = d;
            self.sync_local_path_from_cwd();
            self.local_selected.clear();
            self.refresh_local_list();
        }
        if let Some(err) = &self.local_list_err {
            Self::paint_list_error_label(
                ui,
                theme,
                &Self::localize_local_list_error(ctx, err),
                true,
            );
        }
    }

    fn paint_flux_remote_pane(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &Theme,
        handle: &SshSessionHandle,
        pane_h: f32,
    ) {
        let _ = pane_h;
        ui.spacing_mut().item_spacing.y = 0.0;
        crate::ui::chrome::fill_split_pane(ui, theme, false);
        let _ = Self::clip_flux_pane(ui);
        crate::ui::layout_util::show_split_pane_content(ui, |ui| {
            self.paint_flux_remote_pane_body(ui, ctx, theme, handle, pane_h);
        });
    }

    fn paint_flux_remote_pane_body(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &Theme,
        handle: &SshSessionHandle,
        pane_h: f32,
    ) {
        let pane_w = ui.available_width().min(ui.max_rect().width()).clamp(48.0, 2000.0);
        let remote_cwd = self.cwd.clone();
        let remote_edit_id = egui::Id::unique("sftp_flux_remote_path");
        let mut jump_remote = Self::paint_flux_head_bar(
            ui,
            theme,
            ctx,
            crate::i18n::tr(ctx, "Remote", "远端"),
            self.remote_selected.len(),
            &remote_cwd,
            "sftp_flux_remote_crumbs",
            &mut self.remote_path_editing,
            &mut self.path_edit,
            remote_edit_id,
            "/",
        );
        if self.remote_path_editing {
            if ui.ctx().input(|i| i.key_pressed(egui::Key::Enter))
                && ui.memory(|m| m.has_focus(remote_edit_id))
            {
                self.remote_path_editing = false;
                self.try_spawn_list_from_path_edit(handle, ctx);
            }
            if ui.ctx().input(|i| i.key_pressed(egui::Key::Escape)) {
                self.remote_path_editing = false;
                self.path_edit = self.cwd.display().to_string();
            }
        }
        let busy = !self.busy;
        let can_download = self.has_remote_download_selection();
        Self::flux_tool_row(ui, theme, |ui| {
            // #441：按当前语言的可见标签实量（不写死中文、不拿 tip 量宽）。
            let up_label = crate::i18n::tr(ctx, "Up", "上级");
            let refresh_label = crate::i18n::tr(ctx, "Refresh", "刷新");
            let new_label = crate::i18n::tr(ctx, "New", "新建");
            let download_label = crate::i18n::tr(ctx, "Download", "下载");
            let remote_compact = Self::flux_row_compact(
                ui,
                theme,
                &[up_label, refresh_label, new_label, download_label],
            );
            if Self::flux_action_compact(
                ui,
                theme,
                crate::ui::icons::IconId::ChevronUp,
                up_label,
                crate::i18n::tr(ctx, "Up", "上级"),
                busy,
                remote_compact,
            ) {
                self.spawn_list(handle, Self::remote_parent_dir(&self.cwd), ctx);
            }
            if Self::flux_action_compact(
                ui,
                theme,
                crate::ui::icons::IconId::Refresh,
                refresh_label,
                crate::i18n::tr(ctx, "Refresh", "刷新"),
                busy,
                remote_compact,
            ) {
                self.spawn_list(handle, self.cwd.clone(), ctx);
            }
            if Self::flux_action_compact(
                ui,
                theme,
                crate::ui::icons::IconId::Plus,
                new_label,
                crate::i18n::tr(ctx, "New folder", "新建目录"),
                busy,
                remote_compact,
            ) {
                self.show_mkdir_dialog = true;
            }
            if Self::flux_action_compact(
                ui,
                theme,
                crate::ui::icons::IconId::Download,
                download_label,
                crate::i18n::tr(ctx, "Download selected remote item(s)", "下载所选"),
                can_download,
                remote_compact,
            ) {
                self.download_selected_remote(handle, ctx);
            }
            self.paint_bookmark_row(
                ui,
                theme,
                ctx,
                false,
                self.cwd.clone(),
                &mut jump_remote,
            );
        });
        Self::paint_flux_filter_bar(
            ui,
            theme,
            egui::Id::unique("sftp_flux_remote_filter"),
            &mut self.remote_filter,
            crate::i18n::tr(ctx, "Filter by name", "按名字找"),
            pane_w,
        );
        if let Some(p) = jump_remote.take() {
            self.spawn_list(handle, p, ctx);
        }
        // 错误态占位块放在表头上方，窄栏也不被表头裁切。
        if let Some(err) = self.list_err.clone() {
            let msg = Self::localize_list_error(ctx, &err);
            egui::Frame::NONE
                .fill(theme.color_subtle_inset_fill())
                .stroke(egui::Stroke::new(1.0, theme.red_a128()))
                .corner_radius(theme.radius_list_item())
                .inner_margin(egui::Margin::symmetric(
                    theme.spacing_search_input_x() as i8,
                    theme.spacing_search_input_y() as i8,
                ))
                .show(ui, |ui| {
                    Self::paint_list_error_label(ui, theme, &msg, false);
                    ui.horizontal(|ui| {
                        if crate::ui::chrome::panel_action_primary_icon_button(
                            ui,
                            theme,
                            crate::ui::icons::IconId::Refresh,
                            crate::i18n::tr(ui.ctx(), "Retry", "重试"),
                        )
                        .clicked()
                        {
                            self.list_err = None;
                            self.spawn_list(handle, self.cwd.clone(), ctx);
                        }
                    });
                });
            ui.add_space(theme.spacing_xs());
        }
        let cols_w = ui.available_width().max(80.0);
        let table_cols = FileTableCols::for_width(cols_w);
        if paint_file_table_header(ui, theme, ctx, table_cols, &mut self.remote_sort, "remote") {
            self.apply_remote_sort();
        }
        let list_h = ui.available_height().max(72.0);
        let mut enter_remote: Option<PathBuf> = None;
        ui.visuals_mut().extreme_bg_color = theme.color_split_detail_fill();
        egui::ScrollArea::vertical()
            .id_salt("sftp_flux_remote_list")
            .auto_shrink([false, false])
            .max_height(list_h)
            .show(ui, |ui| {
                let has_dropped = !ui.ctx().input(|i| i.raw.dropped_files.is_empty());
                let is_hovering = ui.ctx().input(|i| {
                    i.pointer
                        .hover_pos()
                        .map_or(false, |pos| ui.clip_rect().contains(pos))
                });
                if has_dropped && is_hovering {
                    let files: Vec<PathBuf> = ui.ctx().input(|i| {
                        i.raw
                            .dropped_files
                            .iter()
                            .map(|f| f.path().to_path_buf())
                            .collect()
                    });
                    if !files.is_empty() {
                        self.request_upload_many(handle, self.cwd.clone(), files, ctx);
                    }
                }
                ui.set_max_width(table_cols.total);
                // 长错误已在表头上方占位；列表内只保留空目录提示。
                if self.list_err.is_none() && self.entries.is_empty() && !self.busy {
                    ui.label(
                        egui::RichText::new(crate::i18n::tr(
                            ctx,
                            "This folder is empty.",
                            "此目录为空。",
                        ))
                        .small()
                        .color(theme.text_tertiary()),
                    );
                }
                let remote_rows: Vec<crate::ssh::SftpEntry> =
                    self.filtered_remote_entries().into_iter().cloned().collect();
                let ordered = remote_rows.iter().map(|e| e.path.clone()).collect::<Vec<_>>();
                let (ctrl, shift) = ui.ctx().input(|i| {
                    (i.modifiers.ctrl || i.modifiers.command, i.modifiers.shift)
                });
                for e in &remote_rows {
                    let sel = self.remote_selected.contains(&e.path);
                    let size_lbl = if e.is_dir {
                        "—".to_string()
                    } else {
                        e.size_human()
                    };
                    let time_lbl = if table_cols.use_compact_mtime() {
                        format_file_mtime_compact(e.modified)
                    } else {
                        format_file_mtime(e.modified)
                    };
                    let extra = format!("{}  {}", e.path.to_string_lossy(), e.permissions);
                    let tip = file_row_tooltip(&e.name, &size_lbl, &time_lbl, &extra);
                    let resp = paint_file_table_row(
                        ui,
                        theme,
                        table_cols,
                        &e.name,
                        &size_lbl,
                        &time_lbl,
                        classify_file_kind(&e.name, e.is_dir),
                        sel,
                        &tip,
                    );
                    if resp.double_clicked() {
                        if e.is_dir {
                            enter_remote = Some(e.path.clone());
                        } else {
                            self.request_open_remote_file(handle, e, ctx);
                        }
                    } else if resp.clicked() {
                        self.remote_selected
                            .apply_click(e.path.clone(), &ordered, ctrl, shift);
                    }
                    resp.context_menu(|ui| {
                        self.remote_row_context_menu(ui, theme, ctx, handle, e);
                    });
                }
            });
        if let Some(d) = enter_remote {
            self.spawn_list(handle, d, ctx);
        }
        if self.tree_busy {
            ui.label(
                egui::RichText::new(crate::i18n::tr(ctx, "Scanning files…", "正在统计文件…"))
                    .small()
                    .color(theme.amber_color()),
            );
        }
    }

    fn paint_flux_prompts(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &Theme,
        handle: &SshSessionHandle,
    ) {
        if self.edit_dirty {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "Local copy changed — upload to server?",
                        "本地改过了，要传回服务器吗？",
                    ))
                    .small()
                    .color(theme.amber_color()),
                );
                if ui
                    .small_button(crate::i18n::tr(ctx, "Upload", "上传"))
                    .clicked()
                {
                    self.request_edit_upload(handle, ctx);
                }
                if ui
                    .small_button(crate::i18n::tr(ctx, "Discard", "放弃"))
                    .clicked()
                {
                    self.edit_dirty = false;
                }
            });
        }
        if let Some((remote, local)) = self.pending_edit_conflict.take() {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "Remote file changed on server — overwrite anyway?",
                        "服务器上的文件已变，仍要覆盖？",
                    ))
                    .small()
                    .color(theme.red_color()),
                );
                if ui
                    .small_button(crate::i18n::tr(ctx, "Upload anyway", "仍上传"))
                    .clicked()
                {
                    self.deferred_upload_files.push((local, remote));
                }
            });
        }
        if let Some(prompt) = self.pending_delete.clone() {
            ui.horizontal(|ui| {
                let label = match &prompt {
                    PendingDeletePrompt::One(p) => format!(
                        "{} {}",
                        crate::i18n::tr(ctx, "Delete?", "删除？"),
                        p.to_string_lossy()
                    ),
                    PendingDeletePrompt::Many(v) => format!(
                        "{} {} {}",
                        crate::i18n::tr(ctx, "Delete", "删除"),
                        v.len(),
                        crate::i18n::tr(ctx, "remote items?", "个远端项？")
                    ),
                };
                ui.label(egui::RichText::new(label).small());
                if ui
                    .small_button(crate::i18n::tr(ctx, "Confirm", "确认"))
                    .clicked()
                {
                    match self.pending_delete.take().unwrap() {
                        PendingDeletePrompt::One(path) => self.spawn_remove(handle, path, ctx),
                        PendingDeletePrompt::Many(paths) => {
                            self.spawn_remove_many(handle, paths, ctx)
                        }
                    }
                }
                if ui
                    .small_button(crate::i18n::tr(ctx, "Cancel", "取消"))
                    .clicked()
                {
                    self.pending_delete = None;
                }
            });
        }
        if self.pending_overwrite.is_some() {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(crate::i18n::tr(
                        ctx,
                        "A file with this name already exists.",
                        "已经有同名文件。",
                    ))
                    .small()
                    .color(theme.amber_color()),
                );
                if ui
                    .small_button(crate::i18n::tr(ctx, "Overwrite", "覆盖"))
                    .clicked()
                {
                    self.confirm_overwrite_with_mode(handle, ctx, WriteMode::Overwrite, None);
                }
                if ui
                    .small_button(crate::i18n::tr(ctx, "Overwrite all", "全部覆盖"))
                    .clicked()
                {
                    self.confirm_overwrite_with_mode(
                        handle,
                        ctx,
                        WriteMode::Overwrite,
                        Some(OverwritePolicy::OverwriteAll),
                    );
                }
                if ui
                    .small_button(crate::i18n::tr(ctx, "Skip", "跳过"))
                    .clicked()
                {
                    self.skip_pending_overwrite(handle, ctx, None);
                }
                if ui
                    .small_button(crate::i18n::tr(ctx, "Skip all", "全部跳过"))
                    .clicked()
                {
                    self.skip_pending_overwrite(handle, ctx, Some(OverwritePolicy::SkipAll));
                }
                if ui
                    .small_button(crate::i18n::tr(ctx, "Resume", "续传"))
                    .clicked()
                {
                    self.confirm_overwrite_with_mode(handle, ctx, WriteMode::Resume, None);
                }
                if ui
                    .small_button(crate::i18n::tr(ctx, "Cancel", "取消"))
                    .clicked()
                {
                    self.pending_overwrite = None;
                }
            });
        }
    }

    fn paint_large_open_prompt(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        theme: &Theme,
        handle: &SshSessionHandle,
    ) {
        let Some(entry) = self.pending_large_open.clone() else {
            return;
        };
        ui.add_space(theme.spacing_xs());
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{}（{}）。{}",
                    entry.name,
                    format_bytes(entry.size),
                    crate::i18n::tr(
                        ctx,
                        "This file is large. Download it to a temp file and open?",
                        "文件比较大，下载到临时文件后再打开？",
                    )
                ))
                .small()
                .color(theme.amber_color()),
            );
            if ui
                .small_button(crate::i18n::tr(ctx, "Download and open", "下载并打开"))
                .clicked()
                && !self.busy
                && self.rx.is_none()
            {
                self.pending_large_open = None;
                self.start_remote_edit(handle, &entry, ctx);
            }
            if ui
                .small_button(crate::i18n::tr(ctx, "Cancel", "取消"))
                .clicked()
            {
                self.pending_large_open = None;
            }
        });
    }

    fn paint_browser_section_frame(theme: &Theme) -> egui::Frame {
        if theme.uses_modern_palette() {
            egui::Frame::NONE.inner_margin(egui::Margin::symmetric((0.0) as i8, (theme.spacing_xs()) as i8))
        } else {
            egui::Frame::NONE
                .fill(theme.color_sftp_section_fill())
                .stroke(theme.sftp_section_stroke())
                .corner_radius(theme.radius_panel())
                .inner_margin(egui::Margin::symmetric(theme.spacing_body_pad() as i8, theme.spacing_body_pad() as i8))
        }
    }

    fn paint_file_list_viewport_frame(theme: &Theme) -> egui::Frame {
        egui::Frame::NONE
            .fill(theme.color_file_list_bg())
            .stroke(if theme.uses_modern_palette() {
                egui::Stroke::NONE
            } else {
                theme.sftp_list_viewport_stroke()
            })
            .corner_radius(theme.radius_panel())
            .inner_margin(egui::Margin::symmetric(theme.spacing_sm() as i8, theme.spacing_sm() as i8))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    // #462：两栏 + 中缝铺满正文宽，右缘无细竖缝；奇数宽度也不丢像素。
    #[test]
    fn flux_pane_widths_fill_content_without_right_sliver() {
        for w in [321.0_f32, 640.0, 777.0, 1200.0] {
            let (l, r) = SftpPanel::flux_pane_widths(w, 1.0);
            assert!((l + 1.0 + r - w).abs() < 0.01, "w={w} l={l} r={r}");
        }
        // 极窄面板仍保住最小可见宽（此时会溢出，交给外层 clip，不出现零宽栏）。
        let (l, r) = SftpPanel::flux_pane_widths(120.0, 1.0);
        assert!(l >= 96.0 && r >= 96.0);
    }

    // #441：图标-only 降级只在「连单个带标签按钮都放不下」时触发；
    // 默认宽度（>= 最宽按钮 + 边距）一律保留完整标签。
    #[test]
    fn flux_compact_only_when_single_labeled_button_cannot_fit() {
        let widest = 80.0_f32;
        assert!(!SftpPanel::flux_compact_from_widths(widest + 8.0, widest));
        assert!(!SftpPanel::flux_compact_from_widths(widest * 4.0, widest));
        assert!(SftpPanel::flux_compact_from_widths(widest - 1.0, widest));
        assert!(SftpPanel::flux_compact_from_widths(0.0, widest));
    }

    // #456：默认文件面板宽度下，英文「Compare folders」与上传/下载并排会超宽，
    // 必须换行；同一宽度下中文「对比目录」仍可一行排下。单个对比按钮本身窄于面板，
    // 换行后完整标签可见，而不是裁成残字。
    #[test]
    fn flux_action_row_english_compare_folders_wraps_at_default_pane_width() {
        egui::__run_test_ui(|ui| {
            let theme = Theme::dark();
            let gap = theme.spacing_panel_gap();
            let min_w = theme.size_control_btn_min_w();
            let measure = |label: &str| {
                crate::ui::chrome::control_button_size(ui, &theme, label, true, min_w).x
            };
            let en_upload = measure("Upload");
            let en_download = measure("Download");
            let en_compare = measure("Compare folders");
            let zh_upload = measure("上传");
            let zh_download = measure("下载");
            let zh_compare = measure("对比目录");

            // 议题复现宽度，以及去掉两侧常见 dock 边距后的正文宽。
            let default_pane_w = 320.0_f32;
            let content_w = (default_pane_w - 16.0).max(280.0);
            assert!(
                en_compare <= content_w,
                "Compare folders button itself must fit the pane so wrapping shows the full label, got {en_compare}"
            );
            assert!(
                !SftpPanel::flux_action_row_fits_one_line(
                    default_pane_w, en_upload, en_download, en_compare, gap
                ),
                "English labels should not fit one line at {default_pane_w}px (upload={en_upload}, download={en_download}, compare={en_compare}, gap={gap})"
            );
            assert!(
                !SftpPanel::flux_action_row_fits_one_line(
                    content_w, en_upload, en_download, en_compare, gap
                ),
                "English labels should not fit one line at content width {content_w}"
            );
            assert!(
                SftpPanel::flux_action_row_fits_one_line(
                    default_pane_w, zh_upload, zh_download, zh_compare, gap
                ),
                "Chinese labels should still fit one line at {default_pane_w}px (upload={zh_upload}, download={zh_download}, compare={zh_compare}, gap={gap})"
            );
            assert!(
                SftpPanel::flux_action_row_fits_one_line(
                    640.0, en_upload, en_download, en_compare, gap
                ),
                "a widened pane should keep English labels on one line"
            );
        });
    }

    fn local_entry(name: &str) -> LocalEntry {
        LocalEntry {
            name: name.to_string(),
            is_dir: false,
            size: 12,
            modified: Utc::now(),
            path: PathBuf::from(r"C:\temp").join(name),
        }
    }

    #[test]
    fn normalize_remote_path_collapses_double_slashes() {
        let n = |s: &str| SftpPanel::normalize_remote_path(PathBuf::from(s));
        assert_eq!(n("//root"), PathBuf::from("/root"));
        assert_eq!(n("/root//demo/"), PathBuf::from("/root/demo"));
        assert_eq!(n("/"), PathBuf::from("/"));
        assert_eq!(n("//"), PathBuf::from("/"));
        assert_eq!(n("."), PathBuf::from("."));
        assert_eq!(n("/C:/Users"), PathBuf::from("C:/Users"));
        assert_eq!(n("/C:/"), PathBuf::from("C:/"));
    }

    #[test]
    fn remote_path_input_trims_and_normalizes() {
        assert_eq!(SftpPanel::remote_path_from_input("  //root/ "), PathBuf::from("/root"));
        assert_eq!(SftpPanel::remote_path_from_input("   "), PathBuf::from("."));
    }

    #[test]
    fn remote_parent_reaches_root() {
        assert_eq!(SftpPanel::remote_parent_dir(Path::new("/root")), PathBuf::from("/"));
        assert_eq!(SftpPanel::remote_parent_dir(Path::new("/")), PathBuf::from("/"));
    }

    #[test]
    fn shell_cd_command_quotes_spaces_and_quotes() {
        let cmd = SftpPanel::shell_cd_command(Path::new("/tmp/my dir"));
        assert_eq!(cmd, "cd '/tmp/my dir'");
        let cmd = SftpPanel::shell_cd_command(Path::new("/tmp/a'b"));
        assert!(cmd.starts_with("cd '"));
        assert!(cmd.contains("'\\''"));
    }

    #[test]
    fn pick_local_by_name_finds_file() {
        let entries = vec![
            local_entry("a.txt"),
            local_entry("gui_e2e_upload.txt"),
        ];
        let path = SftpPanel::pick_local_by_name(&entries, "gui_e2e_upload.txt").unwrap();
        assert_eq!(path.file_name().unwrap(), "gui_e2e_upload.txt");
    }

    #[test]
    fn pick_local_by_name_skips_dirs() {
        let mut dir = local_entry("ignored");
        dir.is_dir = true;
        let entries = vec![dir];
        assert!(SftpPanel::pick_local_by_name(&entries, "ignored").is_none());
    }

    #[test]
    fn pick_remote_by_name_finds_file() {
        use crate::ssh::SftpEntry;
        let entries = vec![SftpEntry {
            name: "gui_e2e_upload.txt".to_string(),
            is_dir: false,
            is_file: true,
            size: 12,
            permissions: "-rw-r--r--".to_string(),
            modified: Utc::now(),
            path: PathBuf::from("/tmp/gui_e2e_upload.txt"),
        }];
        let path = SftpPanel::pick_remote_by_name(&entries, "gui_e2e_upload.txt").unwrap();
        assert_eq!(path.file_name().unwrap(), "gui_e2e_upload.txt");
    }

    #[test]
    fn gui_automation_enabled_reads_env() {
        struct EnvGuard {
            key: &'static str,
            old: Option<String>,
        }
        impl EnvGuard {
            fn set(key: &'static str, val: &str) -> Self {
                let old = std::env::var(key).ok();
                std::env::set_var(key, val);
                Self { key, old }
            }
        }
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                match &self.old {
                    Some(v) => std::env::set_var(self.key, v),
                    None => std::env::remove_var(self.key),
                }
            }
        }

        let _g = EnvGuard::set("MISTTERM_GUI_AUTOMATION", "1");
        assert!(SftpPanel::gui_automation_enabled());
        drop(_g);
        let _g2 = EnvGuard::set("MISTTERM_GUI_AUTOMATION", "true");
        assert!(SftpPanel::gui_automation_enabled());
    }

    #[test]
    fn expand_local_path_tilde_uses_platform_home() {
        let home = crate::platform::home_dir().expect("home");
        assert_eq!(SftpPanel::expand_local_path("~"), home);
        assert_eq!(
            SftpPanel::expand_local_path("~/Downloads"),
            home.join("Downloads")
        );
        assert_eq!(
            SftpPanel::expand_local_path("~\\Downloads"),
            home.join("Downloads")
        );
        let abs = if cfg!(windows) {
            r"C:\Users\demo\docs"
        } else {
            "/tmp/demo"
        };
        assert_eq!(SftpPanel::expand_local_path(abs), PathBuf::from(abs));
    }

    #[test]
    fn local_path_display_never_shows_tilde_form() {
        let home = crate::platform::home_dir().expect("home");
        let shown = SftpPanel::local_path_display(&home.join("Downloads"));
        assert!(!shown.starts_with("~/"), "got {shown}");
        assert!(!shown.starts_with("~\\"), "got {shown}");
        assert_ne!(shown, "~");
        assert!(
            PathBuf::from(&shown).is_absolute() || shown.contains(':'),
            "expected absolute/drive path, got {shown}"
        );
    }


    #[test]
    fn local_path_display_expands_literal_tilde_pathbuf() {
        // 模拟偏好/旧状态把 "~/Downloads" 塞进 PathBuf（非 absolute）的情况。
        let shown = SftpPanel::local_path_display(Path::new("~/Downloads"));
        assert!(!shown.contains("~/"), "got {shown}");
        assert!(!shown.starts_with('~'), "got {shown}");
        let home = crate::platform::home_dir().expect("home");
        assert!(
            shown.starts_with(&*home.to_string_lossy()) || PathBuf::from(&shown).is_absolute(),
            "expected expanded home path, got {shown}"
        );
        let shown2 = SftpPanel::local_path_display(Path::new("~\\Downloads"));
        assert!(!shown2.contains("~/") && !shown2.starts_with('~'), "got {shown2}");
    }

    #[test]
    fn localize_list_error_matches_lowercase_sftp3_permission_denied() {
        // #440 点查：实机错误为 `Failed to read directory ...: [SFTP3] permission denied`
        //（小写 p、带前缀），大小写敏感 contains 对不上——必须小写化匹配。
        let ctx = egui::Context::default();
        crate::i18n::set_language(&ctx, crate::i18n::UiLanguage::Zh);
        let msg = "Failed to read directory /home/mist410s/sftp-denied: [SFTP3] permission denied";
        let got = SftpPanel::localize_list_error(&ctx, msg);
        assert_eq!(got, "没有权限读取该目录，请换路径或点「上级」返回。");
        // 大写 P 的旧形态不回归。
        crate::i18n::set_language(&ctx, crate::i18n::UiLanguage::Zh);
        let got2 = SftpPanel::localize_list_error(&ctx, "Permission denied");
        assert_eq!(got2, "没有权限读取该目录，请换路径或点「上级」返回。");
    }

    #[test]
    fn absolute_local_path_does_not_cwd_join_tilde() {
        let p = SftpPanel::absolute_local_path(Path::new("~/Downloads"));
        let s = p.to_string_lossy();
        assert!(!s.contains("~/"), "got {s}");
        assert!(p.is_absolute(), "got {s}");
    }
}
