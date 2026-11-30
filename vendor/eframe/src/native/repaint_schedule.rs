//! Scheduling helpers so a visible window that asked for a paint does not
//! sleep on `ControlFlow::Wait` until the compositor delivers `RedrawRequested`.
//!
//! See `MISTTERM_PATCH.md`.

use core::time::Duration;
use std::time::Instant;

use winit::{event_loop::ControlFlow, window::WindowId};

use super::winit_integration::{EventResult, PassMode};

/// How long a *visible* window waits for `RedrawRequested` before running a
/// Full pass anyway.
///
/// Upstream uses 250ms and only starts that clock after `check_redraw_requests`
/// itself calls `Window::request_redraw`. On Wayland, `request_redraw` does not
/// emit `RedrawRequested` while a frame callback is in flight
/// (`frame_callback_state == Requested`). `run_ui_and_paint` used to return
/// [`EventResult::Wait`] even when the app had just called `request_repaint`.
/// If the follow-up `UserEvent::RequestRepaint` is dropped as outdated, or
/// `request_repaint_after(16ms)` is coalesced because a delay of 0 is already
/// scheduled, the loop goes to [`ControlFlow::Wait`] and sleeps until some
/// other event — typically a key. A 16ms fallback is short enough for the
/// SSH first-screen bar (~0.8s–1s) and is not a busy-loop.
pub const VISIBLE_REDRAW_FALLBACK: Duration = Duration::from_millis(16);

/// After a logic or Full pass: wait, close, or wake at a given instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduledWake {
    Wait,
    CloseRequested,
    /// The run loop will `request_redraw` when this instant is due, and arm a
    /// visible-window Full fallback if `RedrawRequested` still does not arrive.
    RepaintAt(Instant),
}

impl ScheduledWake {
    pub fn into_event_result(self, window_id: WindowId) -> EventResult {
        match self {
            Self::Wait => EventResult::Wait,
            Self::CloseRequested => EventResult::CloseRequested,
            Self::RepaintAt(when) => EventResult::RepaintAt(window_id, when),
        }
    }
}

/// Convert an egui `repaint_delay` (`Duration::MAX` means "no request") into
/// an optional delay.
pub fn requested_repaint_delay(delay: Duration) -> Option<Duration> {
    (delay != Duration::MAX).then_some(delay)
}

/// Event-loop wake after a logic or Full pass, so the next wake is a timer
/// rather than a compositor `RedrawRequested`.
///
/// `is_hidden` is [`super::winit_integration::is_invisible_or_minimized`]:
/// hidden/minimized windows keep a delay-based wake and must not get a 16ms
/// hot loop.
pub fn scheduled_wake(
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

/// When `request_redraw` has been issued for a visible window, give up waiting
/// for `RedrawRequested` after this instant.
pub fn visible_redraw_deadline(now: Instant) -> Instant {
    now + VISIBLE_REDRAW_FALLBACK
}

/// Overdue `RedrawRequested`: Full for a visible window, LogicOnly if hidden
/// or if the window handle is missing.
pub fn overdue_pass_mode(is_hidden: bool) -> PassMode {
    if is_hidden {
        PassMode::LogicOnly
    } else {
        PassMode::Full
    }
}

/// What to do when a *visible* window's next-repaint instant is already due.
///
/// `3bba1c9` armed `WaitUntil` in the same stack as the pass result, but
/// `check_redraw_requests` still only called `Window::request_redraw()` when
/// that time came and then waited for `RedrawRequested`. On Wayland,
/// `pre_present_notify` leaves `frame_callback_state == Requested`, and winit
/// then returns `None` instead of `RedrawRequested`. A 16ms fallback that
/// never itself presents leaves the last Full frame on screen (Connected
/// chrome, still-dark pane; `x` has no echo because `App::ui` is not running).
///
/// If this window was already presented in the current event-handler stack,
/// running Full again would recurse: the pass's `request_repaint()` (delay 0)
/// is `RepaintAt(now)`, which is immediately due. Throttle that wake instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DueVisibleAction {
    /// Run [`PassMode::Full`] and present from the timer / UserEvent path itself.
    RunFull,
    /// Already presented in this stack; keep a `WaitUntil` at least
    /// [`VISIBLE_REDRAW_FALLBACK`] out.
    Throttle,
}

pub fn due_visible_action(already_painted_this_stack: bool) -> DueVisibleAction {
    if already_painted_this_stack {
        DueVisibleAction::Throttle
    } else {
        DueVisibleAction::RunFull
    }
}

/// After a visible window was just presented, do not honor a delay-0
/// `RepaintAt(now)` in the same stack. The next self-wake is at least
/// [`VISIBLE_REDRAW_FALLBACK`] later. Longer delays are left alone.
pub fn throttle_visible_repaint_at(when: Instant, now: Instant) -> Instant {
    when.max(visible_redraw_deadline(now))
}

pub fn control_flow_from_next_wake(next: Option<Instant>) -> ControlFlow {
    match next {
        Some(t) => ControlFlow::WaitUntil(t),
        None => ControlFlow::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A winit `ApplicationHandler` callback in one event-loop iteration, used
    /// only to pin where a timer-due visible Full may present.
    ///
    /// winit order: `new_events` → this iteration's `WindowEvent`s / `UserEvent`s
    /// → `about_to_wait`. There is no compositor in these unit tests; the
    /// production call sits in `WinitAppWrapper::about_to_wait` in `run.rs`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum EventLoopPhase {
        /// Start of the iteration, before this iteration's clicks, keys, and
        /// any `RedrawRequested` have been delivered into pending input.
        NewEvents,
        /// After every event of this iteration has been delivered.
        AboutToWait,
    }

    /// A timer-due visible Full must not run in [`EventLoopPhase::NewEvents`]:
    /// a `ResumeTimeReached` wake would present without this iteration's
    /// already-queued input, and `handle_event_result` would then throttle
    /// the follow-up wake so the click or key is eaten.
    fn may_present_due_full(phase: EventLoopPhase) -> bool {
        matches!(phase, EventLoopPhase::AboutToWait)
    }

    #[test]
    fn max_delay_means_no_request() {
        assert_eq!(requested_repaint_delay(Duration::MAX), None);
        assert_eq!(
            requested_repaint_delay(Duration::ZERO),
            Some(Duration::ZERO)
        );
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
        // Even an immediate request is not collapsed in a way that would
        // require a 16ms poll here; the delay is honored, and the run loop
        // still throttles invisible windows to 100ms.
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
        // After RepaintAt(now), check_redraw_requests issues request_redraw
        // and stores visible_redraw_deadline(now). If RedrawRequested never
        // arrives, ControlFlow::WaitUntil that deadline is what wakes the
        // loop to run Full — not a later keypress.
        let now = Instant::now();
        let deadline = visible_redraw_deadline(now);
        assert_eq!(deadline, now + VISIBLE_REDRAW_FALLBACK);
        assert_eq!(
            control_flow_from_next_wake(Some(deadline)),
            ControlFlow::WaitUntil(deadline)
        );
        assert_eq!(control_flow_from_next_wake(None), ControlFlow::Wait);
        assert_eq!(overdue_pass_mode(false), PassMode::Full);
        assert_eq!(overdue_pass_mode(true), PassMode::LogicOnly);
    }

    #[test]
    fn request_repaint_after_is_coalesced_when_delay_already_zero() {
        // Mirrors egui ContextImpl::request_repaint_after: the callback
        // (UserEvent) fires only when the new delay is *strictly less* than
        // the one already scheduled. request_repaint() sets delay=0, so a
        // following request_repaint_after(16ms) does not schedule a 16ms
        // UserEvent. The event-loop timer must therefore be armed from the
        // pass result (repaint_delay / has_requested_repaint), not from
        // that second call.
        let mut scheduled = Duration::MAX;
        let mut callback_delays = Vec::new();
        let mut request = |delay: Duration| {
            if delay < scheduled {
                scheduled = delay;
                callback_delays.push(delay);
            }
        };
        request(Duration::ZERO); // request_repaint
        request(Duration::from_millis(16)); // request_repaint_after(16ms)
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
        // Timer wake / UserEvent: present ourselves. Same-stack re-entry
        // after that Full must throttle, not recurse.
        assert_eq!(due_visible_action(false), DueVisibleAction::RunFull);
        assert_eq!(due_visible_action(true), DueVisibleAction::Throttle);
    }

    #[test]
    fn due_full_must_not_run_in_new_events() {
        // Encodes the winit iteration order without a compositor:
        // new_events is first, about_to_wait is after WindowEvents.
        // The due Full belongs only in the later phase.
        let phases = [EventLoopPhase::NewEvents, EventLoopPhase::AboutToWait];
        assert!(!may_present_due_full(EventLoopPhase::NewEvents));
        assert!(may_present_due_full(EventLoopPhase::AboutToWait));
        assert_eq!(
            phases.into_iter().find(|p| may_present_due_full(*p)),
            Some(EventLoopPhase::AboutToWait)
        );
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
}
