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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DueVisibleAction {
    RunFull,
    Throttle,
}

fn due_visible_action(already_painted_this_stack: bool) -> DueVisibleAction {
    due_visible_action_detailed(already_painted_this_stack, None, None, false)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventLoopPhase {
    NewEvents,
    HandleEventResult,
    AboutToWait,
}

fn may_present_due_full(phase: EventLoopPhase) -> bool {
    matches!(phase, EventLoopPhase::AboutToWait)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InteractiveInput {
    PointerButton,
    Key,
    Ime,
    Scroll,
    Touch,
    CursorMove,
    Other,
}

fn input_bypasses_present_throttle(kind: InteractiveInput) -> bool {
    matches!(
        kind,
        InteractiveInput::PointerButton
            | InteractiveInput::Key
            | InteractiveInput::Ime
            | InteractiveInput::Scroll
            | InteractiveInput::Touch
    )
}

fn due_visible_action_detailed(
    already_painted_this_iteration: bool,
    not_before: Option<Instant>,
    now: Option<Instant>,
    unconsumed_input_since_present: bool,
) -> DueVisibleAction {
    if unconsumed_input_since_present {
        return DueVisibleAction::RunFull;
    }
    if already_painted_this_iteration {
        return DueVisibleAction::Throttle;
    }
    if let (Some(not_before), Some(now)) = (not_before, now) {
        if now < not_before {
            return DueVisibleAction::Throttle;
        }
    }
    DueVisibleAction::RunFull
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DueVisibleWake {
    request_redraw: bool,
    present_full: bool,
}

fn due_visible_wake(
    phase: EventLoopPhase,
    already_painted_this_iteration: bool,
    not_before: Option<Instant>,
    now: Option<Instant>,
    unconsumed_input_since_present: bool,
) -> DueVisibleWake {
    let want_shown_frame = matches!(
        due_visible_action_detailed(
            already_painted_this_iteration,
            not_before,
            now,
            unconsumed_input_since_present,
        ),
        DueVisibleAction::RunFull
    );
    let may_present = may_present_due_full(phase);
    DueVisibleWake {
        request_redraw: want_shown_frame && !may_present,
        present_full: want_shown_frame && may_present,
    }
}

fn merge_repaint_at(
    existing: Option<Instant>,
    incoming: Instant,
    last_presented_at: Option<Instant>,
) -> Option<Instant> {
    let existing = existing.filter(|t| last_presented_at.is_none_or(|p| *t > p));
    let incoming = Some(incoming).filter(|t| last_presented_at.is_none_or(|p| *t > p));
    match (existing, incoming) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn throttle_visible_repaint_at(when: Instant, now: Instant) -> Instant {
    when.max(visible_redraw_deadline(now))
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

#[test]
fn due_visible_timer_runs_full_unless_this_stack_already_presented() {
    assert_eq!(due_visible_action(false), DueVisibleAction::RunFull);
    assert_eq!(due_visible_action(true), DueVisibleAction::Throttle);
}

#[test]
fn due_full_must_not_run_in_new_events() {
    let phases = [
        EventLoopPhase::NewEvents,
        EventLoopPhase::HandleEventResult,
        EventLoopPhase::AboutToWait,
    ];
    assert!(!may_present_due_full(EventLoopPhase::NewEvents));
    assert!(!may_present_due_full(EventLoopPhase::HandleEventResult));
    assert!(may_present_due_full(EventLoopPhase::AboutToWait));
    assert_eq!(
        phases.into_iter().find(|p| may_present_due_full(*p)),
        Some(EventLoopPhase::AboutToWait)
    );
}

#[test]
fn delay_zero_user_event_after_a_present_does_not_bypass_the_throttle() {
    let now = Instant::now();
    let not_before = visible_redraw_deadline(now);
    assert_eq!(
        due_visible_action_detailed(false, Some(not_before), Some(now), false),
        DueVisibleAction::Throttle
    );
    assert_eq!(
        due_visible_action_detailed(false, Some(not_before), Some(now), true),
        DueVisibleAction::RunFull
    );
    assert_eq!(
        due_visible_action_detailed(false, Some(not_before), Some(not_before), false),
        DueVisibleAction::RunFull
    );
}

#[test]
fn throttle_must_not_drop_input_that_arrived_after_a_present() {
    let now = Instant::now();
    let not_before = visible_redraw_deadline(now);
    assert_eq!(
        due_visible_action_detailed(true, Some(not_before), Some(now), true),
        DueVisibleAction::RunFull
    );
    assert_eq!(
        due_visible_action_detailed(true, Some(not_before), Some(now), false),
        DueVisibleAction::Throttle
    );
    assert!(input_bypasses_present_throttle(
        InteractiveInput::PointerButton
    ));
    assert!(input_bypasses_present_throttle(InteractiveInput::Key));
    assert!(input_bypasses_present_throttle(InteractiveInput::Ime));
    assert!(input_bypasses_present_throttle(InteractiveInput::Scroll));
    assert!(input_bypasses_present_throttle(InteractiveInput::Touch));
    assert!(!input_bypasses_present_throttle(
        InteractiveInput::CursorMove
    ));
    assert!(!input_bypasses_present_throttle(InteractiveInput::Other));
}

#[test]
fn delay_zero_after_a_present_is_throttled_to_the_fallback_interval() {
    let now = Instant::now();
    assert_eq!(
        throttle_visible_repaint_at(now, now),
        now + VISIBLE_REDRAW_FALLBACK
    );
    assert_eq!(
        throttle_visible_repaint_at(now + Duration::from_millis(1), now),
        now + VISIBLE_REDRAW_FALLBACK
    );
    let later = now + Duration::from_millis(500);
    assert_eq!(throttle_visible_repaint_at(later, now), later);
}

#[test]
fn mid_batch_due_path_requests_redraw_but_does_not_present() {
    let now = Instant::now();
    let floor_elapsed = Some(now);
    for phase in [EventLoopPhase::NewEvents, EventLoopPhase::HandleEventResult] {
        let wake = due_visible_wake(phase, false, floor_elapsed, Some(now), false);
        assert!(
            wake.request_redraw,
            "{phase:?} should restore official request_redraw"
        );
        assert!(
            !wake.present_full,
            "{phase:?} must not Full-present before remaining events"
        );
    }
    let about = due_visible_wake(
        EventLoopPhase::AboutToWait,
        false,
        floor_elapsed,
        Some(now),
        false,
    );
    assert!(!about.request_redraw);
    assert!(about.present_full);
}

#[test]
fn delay_zero_user_event_inside_the_floor_does_not_request_redraw() {
    let now = Instant::now();
    let not_before = visible_redraw_deadline(now);
    let wake = due_visible_wake(
        EventLoopPhase::HandleEventResult,
        false,
        Some(not_before),
        Some(now),
        false,
    );
    assert!(!wake.request_redraw);
    assert!(!wake.present_full);
    let key = due_visible_wake(
        EventLoopPhase::HandleEventResult,
        false,
        Some(not_before),
        Some(now),
        true,
    );
    assert!(key.request_redraw);
    assert!(!key.present_full);
    let key_about = due_visible_wake(
        EventLoopPhase::AboutToWait,
        false,
        Some(not_before),
        Some(now),
        true,
    );
    assert!(!key_about.request_redraw);
    assert!(key_about.present_full);
}

#[test]
fn already_presented_this_iteration_does_not_request_redraw_without_input() {
    let now = Instant::now();
    let not_before = visible_redraw_deadline(now);
    let wake = due_visible_wake(
        EventLoopPhase::HandleEventResult,
        true,
        Some(not_before),
        Some(now),
        false,
    );
    assert!(!wake.request_redraw);
    assert!(!wake.present_full);
}

#[test]
fn merge_repaint_at_ignores_stale_due_instant_after_present() {
    let base = Instant::now();
    let due_before_redraw = base;
    let presented_at = base + Duration::from_millis(1);
    let next_idle = presented_at + Duration::from_secs(5);
    assert_eq!(
        merge_repaint_at(Some(due_before_redraw), next_idle, Some(presented_at)),
        Some(next_idle)
    );
    assert_eq!(
        merge_repaint_at(Some(presented_at), next_idle, Some(presented_at)),
        Some(next_idle)
    );
}

#[test]
fn merge_repaint_at_ignores_stale_incoming_user_event_before_present() {
    let base = Instant::now();
    let stale_user_event = base;
    let presented_at = base + Duration::from_millis(1);
    let existing_idle = presented_at + Duration::from_secs(5);
    assert_eq!(
        merge_repaint_at(Some(existing_idle), stale_user_event, Some(presented_at)),
        Some(existing_idle)
    );
    assert_eq!(
        merge_repaint_at(None, stale_user_event, Some(presented_at)),
        None
    );
}

#[test]
fn merge_repaint_at_keeps_earlier_future_request() {
    let presented_at = Instant::now();
    let idle = presented_at + Duration::from_secs(5);
    let cursor = presented_at + Duration::from_millis(265);
    assert_eq!(
        merge_repaint_at(Some(idle), cursor, Some(presented_at)),
        Some(cursor)
    );
    assert_eq!(
        merge_repaint_at(Some(cursor), idle, Some(presented_at)),
        Some(cursor)
    );
}
