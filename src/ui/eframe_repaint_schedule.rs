//! Runnable copy of `vendor/eframe/src/native/repaint_schedule.rs` policy tests.
//!
//! `eframe` is a path-patched dependency, not a workspace member, so its own
//! `#[cfg(test)]` module is not executed by `cargo test --lib`. These
//! assertions must stay in sync with that file.

use core::time::Duration;
use std::time::Instant;

const VISIBLE_REDRAW_FALLBACK: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScheduledWake {
    Wait,
    CloseRequested,
    RepaintAt(Instant),
}

fn requested_repaint_delay(delay: Duration) -> Option<Duration> {
    (delay != Duration::MAX).then_some(delay)
}

fn scheduled_wake(
    should_close: bool,
    is_hidden: bool,
    requested_delay: Option<Duration>,
    now: Instant,
) -> ScheduledWake {
    if should_close {
        return ScheduledWake::CloseRequested;
    }
    let Some(delay) = requested_delay else {
        return ScheduledWake::Wait;
    };
    if is_hidden {
        return ScheduledWake::RepaintAt(now + delay);
    }
    let when = if delay <= VISIBLE_REDRAW_FALLBACK {
        now
    } else {
        now + delay
    };
    ScheduledWake::RepaintAt(when)
}

fn visible_redraw_deadline(now: Instant) -> Instant {
    now + VISIBLE_REDRAW_FALLBACK
}

fn overdue_is_full(is_hidden: bool) -> bool {
    !is_hidden
}

#[test]
fn max_delay_means_no_request() {
    assert_eq!(requested_repaint_delay(Duration::MAX), None);
    assert_eq!(requested_repaint_delay(Duration::ZERO), Some(Duration::ZERO));
    assert_eq!(
        requested_repaint_delay(Duration::from_millis(16)),
        Some(Duration::from_millis(16))
    );
}

#[test]
fn immediate_repaint_on_visible_window_is_due_now() {
    let now = Instant::now();
    assert_eq!(
        scheduled_wake(false, false, Some(Duration::ZERO), now),
        ScheduledWake::RepaintAt(now)
    );
    assert_eq!(
        scheduled_wake(false, false, Some(VISIBLE_REDRAW_FALLBACK), now),
        ScheduledWake::RepaintAt(now)
    );
}

#[test]
fn long_delay_stays_a_timer_not_a_hot_loop() {
    let now = Instant::now();
    let delay = Duration::from_millis(500);
    assert_eq!(
        scheduled_wake(false, false, Some(delay), now),
        ScheduledWake::RepaintAt(now + delay)
    );
}

#[test]
fn hidden_window_keeps_the_requested_delay() {
    let now = Instant::now();
    assert_eq!(
        scheduled_wake(false, true, Some(Duration::ZERO), now),
        ScheduledWake::RepaintAt(now)
    );
    let delay = Duration::from_millis(200);
    assert_eq!(
        scheduled_wake(false, true, Some(delay), now),
        ScheduledWake::RepaintAt(now + delay)
    );
}

#[test]
fn no_request_or_close() {
    let now = Instant::now();
    assert_eq!(scheduled_wake(false, false, None, now), ScheduledWake::Wait);
    assert_eq!(
        scheduled_wake(true, false, Some(Duration::ZERO), now),
        ScheduledWake::CloseRequested
    );
}

#[test]
fn withheld_redraw_path_arms_wait_until_and_runs_full() {
    let now = Instant::now();
    let deadline = visible_redraw_deadline(now);
    assert_eq!(deadline, now + VISIBLE_REDRAW_FALLBACK);
    assert!(overdue_is_full(false));
    assert!(!overdue_is_full(true));
}

#[test]
fn request_repaint_after_is_coalesced_when_delay_already_zero() {
    let mut scheduled = Duration::MAX;
    let mut callback_delays = Vec::new();
    let mut request = |delay: Duration| {
        if delay < scheduled {
            scheduled = delay;
            callback_delays.push(delay);
        }
    };
    request(Duration::ZERO);
    request(Duration::from_millis(16));
    assert_eq!(callback_delays, vec![Duration::ZERO]);
    assert_eq!(scheduled, Duration::ZERO);
    let now = Instant::now();
    assert_eq!(
        scheduled_wake(false, false, requested_repaint_delay(scheduled), now),
        ScheduledWake::RepaintAt(now)
    );
}
