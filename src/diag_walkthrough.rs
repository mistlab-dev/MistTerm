//! Walkthrough diagnostics (PR #522). Info-level, target `mist_diag`.
//!
//! Enable with `MIST_LOG=1`, `RUST_LOG=…`, `MIST_LOG_FILE=…`, or `~/mist-debug-log`.
//! Never logs secrets, passwords, or full PTY payloads — only lengths, a short
//! hex prefix, and classify / timing / control-flow facts.

use std::fmt::Write;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

pub const TARGET: &str = "mist_diag";

const PREFIX_MAX: usize = 16;

/// Hex of the first `n` bytes (capped). Never includes the rest of the payload.
pub fn prefix_hex(data: &[u8], n: usize) -> String {
    let take = n.min(data.len()).min(PREFIX_MAX);
    let mut s = String::with_capacity(take * 3);
    for (i, b) in data.iter().take(take).enumerate() {
        if i > 0 {
            s.push(' ');
        }
        let _ = write!(s, "{b:02x}");
    }
    if data.len() > take {
        s.push_str(" …");
    }
    if s.is_empty() {
        s.push('-');
    }
    s
}

/// Length plus a short hex prefix. Large uninteresting chunks omit the prefix.
pub fn bytes_brief(data: &[u8]) -> String {
    if data.is_empty() {
        return "len=0".to_string();
    }
    let interesting = data.len() <= 64
        || matches!(
            data.first(),
            Some(0x00 | b'0' | b'*' | 0x18 | 0x1b | b'C' | b'\r' | b'\n')
        );
    if interesting {
        format!("len={} prefix={}", data.len(), prefix_hex(data, PREFIX_MAX))
    } else {
        format!("len={} prefix=omitted(large)", data.len())
    }
}

/// Classify a PTY input byte for logs without revealing the key itself.
pub fn input_byte_class(data: &[u8]) -> &'static str {
    match data.first() {
        None => "empty",
        Some(b'\r') | Some(b'\n') => "enter",
        Some(b'\t') => "tab",
        Some(0x03) => "ctrl_c",
        Some(0x04) => "ctrl_d",
        Some(0x1b) => "esc_or_csi",
        Some(b) if *b < 0x20 => "control",
        Some(b) if *b < 0x80 => "printable_or_ascii",
        Some(_) => "non_ascii",
    }
}

static LOGIC_COUNT: AtomicUsize = AtomicUsize::new(0);
static UI_COUNT: AtomicUsize = AtomicUsize::new(0);
static SHOW_COUNT: AtomicUsize = AtomicUsize::new(0);
static SSH_OUT_COUNT: AtomicUsize = AtomicUsize::new(0);
static LAST_LOGIC_MS: AtomicU64 = AtomicU64::new(0);
static LAST_UI_MS: AtomicU64 = AtomicU64::new(0);
static LAST_SHOW_MS: AtomicU64 = AtomicU64::new(0);
static LAST_SSH_OUT_MS: AtomicU64 = AtomicU64::new(0);
static START: OnceLock<Instant> = OnceLock::new();

fn mono_ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// First `burst` calls always succeed, then at most once per `min_ms`.
pub fn rate_ok(count: &AtomicUsize, last_ms: &AtomicU64, burst: usize, min_ms: u64) -> bool {
    let n = count.fetch_add(1, Ordering::Relaxed) + 1;
    if n <= burst {
        last_ms.store(mono_ms(), Ordering::Relaxed);
        return true;
    }
    let now = mono_ms();
    let prev = last_ms.load(Ordering::Relaxed);
    if now.saturating_sub(prev) >= min_ms {
        last_ms.store(now, Ordering::Relaxed);
        true
    } else {
        false
    }
}

pub fn should_log_logic() -> bool {
    rate_ok(&LOGIC_COUNT, &LAST_LOGIC_MS, 8, 250)
}

pub fn should_log_ui() -> bool {
    rate_ok(&UI_COUNT, &LAST_UI_MS, 8, 250)
}

pub fn should_log_show() -> bool {
    rate_ok(&SHOW_COUNT, &LAST_SHOW_MS, 8, 250)
}

/// Large SSH output notifies: first few, then at most once per 250ms.
pub fn should_log_ssh_output() -> bool {
    rate_ok(&SSH_OUT_COUNT, &LAST_SSH_OUT_MS, 16, 250)
}

pub fn logic_count() -> usize {
    LOGIC_COUNT.load(Ordering::Relaxed)
}

pub fn ui_count() -> usize {
    UI_COUNT.load(Ordering::Relaxed)
}

pub fn show_count() -> usize {
    SHOW_COUNT.load(Ordering::Relaxed)
}

/// Count Key(pressed)/Text/IME-commit events. No key text is copied.
pub fn key_event_counts(events: &[egui::Event]) -> (usize, usize, usize) {
    let mut keys = 0usize;
    let mut texts = 0usize;
    let mut ime = 0usize;
    for e in events {
        match e {
            egui::Event::Key { pressed: true, .. } => keys += 1,
            egui::Event::Text(_) => texts += 1,
            egui::Event::Ime(egui::ImeEvent::Commit(_)) => ime += 1,
            _ => {}
        }
    }
    (keys, texts, ime)
}
