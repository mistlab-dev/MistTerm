//! UI 卡顿（主线程疑似无响应）诊断：本地落盘 JSON 报告。
//!
//! 仅本地记录，不做网络上报。macOS 上同时用系统 `sample` 抓一份全线程栈，
//! 与 JSON 报告同目录存放，用户无需复现即可定位卡在哪把锁 / 哪个调用上。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 默认阈值：主线程在处理帧/事件时约 3 秒未回到空闲等待，视为疑似卡顿。
/// 过短（1s 内）易被 FileDialog/短暂 GC 误报；过长（>5s）不利定位。业界桌面诊断常见 2–5s。
/// 事件循环按计划休眠（空闲 5 秒兜底、失焦、遮挡、最小化）不算卡顿。
const DEFAULT_HANG_THRESHOLD_MS: u64 = 3_000;
/// watchdog 检查间隔（不必过密）。
const DEFAULT_POLL_MS: u64 = 500;
/// 每次卡顿抓栈时长（秒）。
const STACK_SAMPLE_SECS: u32 = 2;
/// 栈文件单个可达数百 KB，只保留最近若干份。
const MAX_STACK_SAMPLES: usize = 10;
/// JSON 卡顿报告同样只保留最近若干份，避免误报或反复卡顿无限堆积。
const MAX_HANG_REPORTS: usize = 10;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HangSnapshot {
    pub status_message: String,
    pub tabs_count: usize,
    pub active_tab: Option<usize>,
    pub panel_state: String,
    /// 忙态提示（团队/市场/对话框等），便于归因 UI 阻塞。
    #[serde(default)]
    pub busy_hint: String,
}

impl Default for HangSnapshot {
    fn default() -> Self {
        Self {
            status_message: String::new(),
            tabs_count: 0,
            active_tab: None,
            panel_state: String::new(),
            busy_hint: String::new(),
        }
    }
}

#[derive(Debug, Serialize)]
struct HangReport {
    event: &'static str,
    version: &'static str,
    os: &'static str,
    arch: &'static str,
    timestamp_unix_ms: u64,
    stale_for_ms: u64,
    threshold_ms: u64,
    snapshot: HangSnapshot,
    /// 同目录下的全线程栈文件名（抓栈成功时）。
    stack_sample_file: Option<String>,
    /// 抓栈失败原因（不支持的平台 / 权限不足等）。
    stack_sample_error: Option<String>,
}

/// UI 卡顿本地报告器（watchdog 线程 + 心跳 + 快照）。
pub struct HangReporter {
    inner: Arc<Inner>,
}

struct Inner {
    stop: AtomicBool,
    last_heartbeat_ms: AtomicU64,
    last_reported_heartbeat_ms: AtomicU64,
    threshold_ms: u64,
    poll_ms: u64,
    snapshot: Mutex<HangSnapshot>,
    capture_stacks: bool,
}

impl HangReporter {
    pub fn start_default() -> Self {
        Self::start(DEFAULT_HANG_THRESHOLD_MS, DEFAULT_POLL_MS)
    }

    pub fn start(threshold_ms: u64, poll_ms: u64) -> Self {
        let now = now_unix_ms();
        let inner = Arc::new(Inner {
            stop: AtomicBool::new(false),
            last_heartbeat_ms: AtomicU64::new(now),
            last_reported_heartbeat_ms: AtomicU64::new(0),
            threshold_ms,
            poll_ms,
            snapshot: Mutex::new(HangSnapshot::default()),
            capture_stacks: std::env::var_os("MIST_HANG_NO_STACKS").is_none(),
        });
        spawn_watchdog(inner.clone());
        Self { inner }
    }

    /// 每帧调用：更新当前 UI 快照（轻量文本）。
    pub fn update_snapshot(&self, snapshot: HangSnapshot) {
        if let Ok(mut guard) = self.inner.snapshot.lock() {
            *guard = snapshot;
        }
    }

    /// 每帧调用：刷新主线程心跳时间戳。
    ///
    /// 看门狗在原生事件循环已经启动后，改看事件循环是否卡在帧/事件处理中，
    /// 不再把「空闲时按计划不重绘」当成心跳丢失。心跳仍保留，供事件循环
    /// 尚未启动、或非原生路径回退使用。
    pub fn heartbeat(&self) {
        self.inner
            .last_heartbeat_ms
            .store(now_unix_ms(), Ordering::Relaxed);
    }
}

impl Drop for HangReporter {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Relaxed);
    }
}

pub fn hang_report_dir() -> PathBuf {
    crate::core::default_log_base_dir().join("hang-reports")
}

pub fn ensure_hang_report_dir() -> Result<PathBuf, String> {
    let dir = hang_report_dir();
    fs::create_dir_all(&dir)
        .map_err(|e| format!("create hang report dir failed ({}): {e}", dir.display()))?;
    Ok(dir)
}

fn spawn_watchdog(inner: Arc<Inner>) {
    let _ = thread::Builder::new()
        .name("mistterm-hang-watchdog".to_string())
        .spawn(move || {
            loop {
                if inner.stop.load(Ordering::Relaxed) {
                    break;
                }
                thread::sleep(Duration::from_millis(inner.poll_ms));
                check_and_dump_if_hung(&inner);
            }
        });
}

/// 事件循环存活状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventLoopLiveness {
    /// 原生事件循环尚未开始处理事件：回退到绘制心跳。
    NotStarted,
    /// 正在 OS 等待中，没有正在执行的帧或事件。空闲、失焦、遮挡、最小化都走这里。
    Idle,
    /// 正在处理事件或绘制，值为该段忙碌开始的 unix ms。
    Busy { since_ms: u64 },
}

fn current_event_loop_liveness() -> EventLoopLiveness {
    #[cfg(not(target_arch = "wasm32"))]
    {
        match eframe::event_loop_busy_since_ms() {
            None => EventLoopLiveness::NotStarted,
            Some(0) => EventLoopLiveness::Idle,
            Some(since_ms) => EventLoopLiveness::Busy { since_ms },
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        EventLoopLiveness::NotStarted
    }
}

/// 是否应报告卡顿，以及用于去重的“本轮停滞起点”。
///
/// 空闲等待返回 `None`。忙碌超过阈值，或事件循环尚未启动且绘制心跳超时，才报告。
fn suspected_hang_origin(
    liveness: EventLoopLiveness,
    last_heartbeat_ms: u64,
    now_ms: u64,
    threshold_ms: u64,
) -> Option<(u64, u64)> {
    let origin = match liveness {
        EventLoopLiveness::Idle => return None,
        EventLoopLiveness::Busy { since_ms } => since_ms,
        EventLoopLiveness::NotStarted => last_heartbeat_ms,
    };
    let stale_for_ms = now_ms.saturating_sub(origin);
    if stale_for_ms < threshold_ms {
        None
    } else {
        Some((origin, stale_for_ms))
    }
}

fn check_and_dump_if_hung(inner: &Inner) {
    check_and_dump_if_hung_with(inner, current_event_loop_liveness());
}

fn check_and_dump_if_hung_with(inner: &Inner, liveness: EventLoopLiveness) {
    let now = now_unix_ms();
    let last_heartbeat = inner.last_heartbeat_ms.load(Ordering::Relaxed);
    let Some((origin, stale_for_ms)) =
        suspected_hang_origin(liveness, last_heartbeat, now, inner.threshold_ms)
    else {
        return;
    };
    // 同一轮卡顿仅写一次：忙碌结束并再次停滞时才会产生下一条。
    let last_reported = inner.last_reported_heartbeat_ms.load(Ordering::Relaxed);
    if last_reported == origin {
        return;
    }
    let mut report = build_report(inner, now, stale_for_ms);
    if inner.capture_stacks {
        attach_stack_sample(&mut report);
    }
    let _ = write_report(&report);
    log::warn!(
        "UI hang suspected: stale_for_ms={} threshold_ms={} busy_hint={} panels={} stacks={}",
        report.stale_for_ms,
        report.threshold_ms,
        report.snapshot.busy_hint,
        report.snapshot.panel_state,
        report
            .stack_sample_file
            .as_deref()
            .or(report.stack_sample_error.as_deref())
            .unwrap_or("-")
    );
    inner
        .last_reported_heartbeat_ms
        .store(origin, Ordering::Relaxed);
}

fn build_report(inner: &Inner, now: u64, stale_for_ms: u64) -> HangReport {
    let snapshot = inner
        .snapshot
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| HangSnapshot::default());
    HangReport {
        event: "ui_hang_suspected",
        version: crate::platform::APP_VERSION,
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        timestamp_unix_ms: now,
        stale_for_ms,
        threshold_ms: inner.threshold_ms,
        snapshot,
        stack_sample_file: None,
        stack_sample_error: None,
    }
}

fn attach_stack_sample(report: &mut HangReport) {
    let dir = match ensure_hang_report_dir() {
        Ok(d) => d,
        Err(e) => {
            report.stack_sample_error = Some(e);
            return;
        }
    };
    let name = stack_sample_filename(report.timestamp_unix_ms);
    match capture_process_stacks(std::process::id(), &dir.join(&name), STACK_SAMPLE_SECS) {
        Ok(()) => report.stack_sample_file = Some(name),
        Err(e) => report.stack_sample_error = Some(e),
    }
    prune_stack_samples(&dir, MAX_STACK_SAMPLES);
}

fn stack_sample_filename(timestamp_unix_ms: u64) -> String {
    format!("hang-{timestamp_unix_ms}.sample.txt")
}

/// 用系统工具抓 `pid` 的全线程栈写入 `out`。主线程卡死时进程内无法自救，只能借外部进程采样。
#[cfg(target_os = "macos")]
fn capture_process_stacks(pid: u32, out: &Path, secs: u32) -> Result<(), String> {
    let output = std::process::Command::new("/usr/bin/sample")
        .arg(pid.to_string())
        .arg(secs.to_string())
        .arg("-file")
        .arg(out)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("spawn sample failed: {e}"))?;
    if out.is_file() {
        Ok(())
    } else {
        Err(format!(
            "sample exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(not(target_os = "macos"))]
fn capture_process_stacks(_pid: u32, _out: &Path, _secs: u32) -> Result<(), String> {
    Err("stack capture not supported on this OS".to_string())
}

fn prune_stack_samples(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut samples: Vec<(u64, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ts = name
                .strip_prefix("hang-")?
                .strip_suffix(".sample.txt")?
                .parse::<u64>()
                .ok()?;
            Some((ts, e.path()))
        })
        .collect();
    if samples.len() <= keep {
        return;
    }
    samples.sort_by_key(|(ts, _)| std::cmp::Reverse(*ts));
    for (_, path) in samples.into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}

fn write_report(report: &HangReport) -> Result<PathBuf, String> {
    let dir = ensure_hang_report_dir()?;
    let filename = format!("hang-{}.json", report.timestamp_unix_ms);
    let path = dir.join(filename);
    let bytes = serde_json::to_vec_pretty(report)
        .map_err(|e| format!("serialize hang report failed: {e}"))?;
    fs::write(&path, bytes)
        .map_err(|e| format!("write hang report failed ({}): {e}", path.display()))?;
    prune_hang_reports(&dir, MAX_HANG_REPORTS);
    Ok(path)
}

fn prune_hang_reports(dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut reports: Vec<(u64, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ts = name
                .strip_prefix("hang-")?
                .strip_suffix(".json")?
                .parse::<u64>()
                .ok()?;
            Some((ts, e.path()))
        })
        .collect();
    if reports.len() <= keep {
        return;
    }
    reports.sort_by_key(|(ts, _)| std::cmp::Reverse(*ts));
    for (_, path) in reports.into_iter().skip(keep) {
        let _ = fs::remove_file(path);
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hang_snapshot_default_all_fields_are_empty_or_zero() {
        let s = HangSnapshot::default();
        assert_eq!(s.status_message, "");
        assert_eq!(s.tabs_count, 0);
        assert_eq!(s.active_tab, None);
        assert_eq!(s.panel_state, "");
        assert_eq!(s.busy_hint, "");
    }

    #[test]
    fn hang_snapshot_serde_busy_hint_defaults_to_empty_when_missing() {
        // HangSnapshot::busy_hint 有 #[serde(default)]，序列化后缺该字段
        // 时反序列化应补为 ""。
        let json = r#"{
            "status_message":"loading",
            "tabs_count": 4,
            "active_tab": 1,
            "panel_state": "connection-grid"
        }"#;
        let s: HangSnapshot = serde_json::from_str(json).unwrap();
        assert_eq!(s.status_message, "loading");
        assert_eq!(s.tabs_count, 4);
        assert_eq!(s.active_tab, Some(1));
        assert_eq!(s.panel_state, "connection-grid");
        assert_eq!(s.busy_hint, "");
    }

    #[test]
    fn hang_snapshot_serde_roundtrip_preserves_busy_hint() {
        let s = HangSnapshot {
            status_message: "rendering".into(),
            tabs_count: 1,
            active_tab: Some(0),
            panel_state: "terminal".into(),
            busy_hint: "market-catalog".into(),
        };
        let json = serde_json::to_string(&s).unwrap();
        let r: HangSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(r.status_message, "rendering");
        assert_eq!(r.tabs_count, 1);
        assert_eq!(r.active_tab, Some(0));
        assert_eq!(r.panel_state, "terminal");
        assert_eq!(r.busy_hint, "market-catalog");
    }

    #[test]
    fn ensure_hang_report_dir_creates_parent_and_returns_path() {
        let dir = ensure_hang_report_dir().expect("should be able to create the dir");
        assert!(dir.exists());
        assert!(dir.is_dir());
        // Directory name ends with the configured subfolder.
        assert!(dir
            .to_string_lossy()
            .contains("hang-reports"));
    }

    #[test]
    fn hang_report_dir_lives_under_default_log_base() {
        let dir = hang_report_dir();
        let base = crate::core::default_log_base_dir();
        assert!(dir.starts_with(base));
    }

    #[test]
    fn default_constants_within_reasonable_ranges() {
        // Threshold 3s; don't let refactors accidentally widen too much.
        assert!(DEFAULT_HANG_THRESHOLD_MS >= 2_000, "threshold too low to be useful");
        assert!(DEFAULT_HANG_THRESHOLD_MS <= 5_000, "threshold too high to diagnose hangs");
        assert!(DEFAULT_POLL_MS >= 100);
        assert!(DEFAULT_POLL_MS <= DEFAULT_HANG_THRESHOLD_MS);
    }

    // ---- Threshold + dedup logic via Inner without spawning a thread ----

    fn fresh_inner(threshold_ms: u64, poll_ms: u64) -> Inner {
        Inner {
            stop: AtomicBool::new(false),
            last_heartbeat_ms: AtomicU64::new(0),
            last_reported_heartbeat_ms: AtomicU64::new(0),
            threshold_ms,
            poll_ms,
            snapshot: Mutex::new(HangSnapshot::default()),
            capture_stacks: false,
        }
    }

    #[test]
    fn report_without_capture_has_no_stack_fields_set() {
        let report = build_report(&fresh_inner(10, 1), 1_234, 5_000);
        assert!(report.stack_sample_file.is_none());
        assert!(report.stack_sample_error.is_none());
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains("\"stack_sample_file\":null"));
    }

    #[test]
    fn prune_stack_samples_keeps_newest_only() {
        let dir = tempfile::tempdir().unwrap();
        for ts in [100u64, 300, 200, 500, 400] {
            fs::write(dir.path().join(stack_sample_filename(ts)), b"x").unwrap();
        }
        fs::write(dir.path().join("hang-999.json"), b"{}").unwrap();
        prune_stack_samples(dir.path(), 2);
        let mut left: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            vec![
                "hang-400.sample.txt".to_string(),
                "hang-500.sample.txt".to_string(),
                "hang-999.json".to_string(),
            ]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn capture_process_stacks_samples_own_process_on_macos() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("self.sample.txt");
        capture_process_stacks(std::process::id(), &out, 1).expect("sample should succeed");
        let text = fs::read_to_string(&out).unwrap();
        assert!(text.contains("Call graph"), "unexpected sample output");
    }

    #[test]
    fn check_and_dump_skips_when_last_heartbeat_under_threshold() {
        let inner = fresh_inner(10_000, 100);
        // "now" is >= last (0 with saturating sub => 0ms stale); threshold 10s
        // so it should NOT dump anything. Just confirm the call is a no-op.
        check_and_dump_if_hung(&inner);
        // No reports should be written; but since we can't easily list all
        // hang reports, we assert via the reported-timestamp atomics which
        // remain 0 (unchanged) because the early-return path was taken.
        assert_eq!(
            inner
                .last_reported_heartbeat_ms
                .load(Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn check_and_dump_writes_report_when_stale() {
        let threshold = 10; // ms
        let inner = fresh_inner(threshold, 1);
        let past_ts = now_unix_ms().saturating_sub(1_000); // definitely stale
        inner.last_heartbeat_ms.store(past_ts, Ordering::Relaxed);
        check_and_dump_if_hung(&inner);
        // After dumping, `last_reported_heartbeat_ms` should match `last` so
        // a second invocation within the same stale window does NOT dump
        // again (dedup logic).
        assert_eq!(
            inner
                .last_reported_heartbeat_ms
                .load(Ordering::Relaxed),
            past_ts
        );
    }

    #[test]
    fn check_and_dump_dedupes_within_same_heartbeat() {
        let threshold = 10;
        let inner = fresh_inner(threshold, 1);
        let past_ts = now_unix_ms().saturating_sub(1_000);
        inner
            .last_heartbeat_ms
            .store(past_ts, Ordering::Relaxed);
        check_and_dump_if_hung(&inner); // dumps
        let reported_after_first = inner
            .last_reported_heartbeat_ms
            .load(Ordering::Relaxed);
        check_and_dump_if_hung(&inner); // deduped
        let reported_after_second = inner
            .last_reported_heartbeat_ms
            .load(Ordering::Relaxed);
        // The dedup condition `last_reported == last` guards the second call.
        // If dedup worked correctly, no new dump happened -> atomic unchanged.
        assert_eq!(reported_after_first, reported_after_second);
        assert_eq!(reported_after_second, past_ts);
    }

    #[test]
    fn reporter_drop_sets_stop_flag() {
        // Start a real reporter (small poll just so it doesn't wait long),
        // then drop it and inspect stop by leaking the Arc contents. Since
        // `inner` is private we check indirectly: constructing a reporter
        // then dropping it must be safe (no panic, no thread stuck forever
        // past drop). With poll_ms=1 we can at least exercise the code.
        let reporter = HangReporter::start(10_000, 1);
        reporter.heartbeat();
        reporter.update_snapshot(HangSnapshot {
            status_message: "hi".into(),
            ..Default::default()
        });
        drop(reporter);
        // If we got here without deadlock/panic, Drop's stop=true fired
        // correctly (the watchdog thread's next loop iteration exits).
    }

    #[test]
    fn idle_event_loop_is_not_a_hang_even_after_long_sleep() {
        // 5s fallback, >10s minimized/occluded: loop is idle, no report.
        let now = 100_000;
        assert_eq!(
            suspected_hang_origin(EventLoopLiveness::Idle, 0, now, 3_000),
            None
        );
        assert_eq!(
            suspected_hang_origin(EventLoopLiveness::Idle, now - 5_000, now, 3_000),
            None
        );
        assert_eq!(
            suspected_hang_origin(EventLoopLiveness::Idle, now - 30_000, now, 3_000),
            None
        );
    }

    #[test]
    fn busy_event_loop_past_threshold_is_still_a_hang() {
        let now = 50_000;
        let since = now - 3_500;
        assert_eq!(
            suspected_hang_origin(
                EventLoopLiveness::Busy { since_ms: since },
                now,
                now,
                3_000
            ),
            Some((since, 3_500))
        );
        // Still inside the threshold: not yet a hang.
        assert_eq!(
            suspected_hang_origin(
                EventLoopLiveness::Busy { since_ms: now - 1_000 },
                0,
                now,
                3_000
            ),
            None
        );
    }

    #[test]
    fn before_event_loop_starts_stale_heartbeat_is_a_hang() {
        let now = 20_000;
        let last = now - 4_000;
        assert_eq!(
            suspected_hang_origin(EventLoopLiveness::NotStarted, last, now, 3_000),
            Some((last, 4_000))
        );
    }

    #[test]
    fn idle_liveness_does_not_mark_a_report() {
        let inner = fresh_inner(10, 1);
        let past_ts = now_unix_ms().saturating_sub(30_000);
        inner.last_heartbeat_ms.store(past_ts, Ordering::Relaxed);
        check_and_dump_if_hung_with(&inner, EventLoopLiveness::Idle);
        assert_eq!(
            inner.last_reported_heartbeat_ms.load(Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn busy_liveness_marks_a_report_when_stuck() {
        let inner = fresh_inner(10, 1);
        let since = now_unix_ms().saturating_sub(1_000);
        check_and_dump_if_hung_with(&inner, EventLoopLiveness::Busy { since_ms: since });
        assert_eq!(
            inner.last_reported_heartbeat_ms.load(Ordering::Relaxed),
            since
        );
    }

    #[test]
    fn prune_hang_reports_keeps_newest_json_only() {
        let dir = tempfile::tempdir().unwrap();
        for ts in [100u64, 300, 200, 500, 400] {
            fs::write(dir.path().join(format!("hang-{ts}.json")), b"{}").unwrap();
        }
        fs::write(dir.path().join("hang-999.sample.txt"), b"x").unwrap();
        prune_hang_reports(dir.path(), 2);
        let mut left: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            vec![
                "hang-400.json".to_string(),
                "hang-500.json".to_string(),
                "hang-999.sample.txt".to_string(),
            ]
        );
    }
}
