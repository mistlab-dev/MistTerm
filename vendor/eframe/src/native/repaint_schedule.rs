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

pub fn control_flow_from_next_wake(next: Option<Instant>) -> ControlFlow {
    match next {
        Some(t) => ControlFlow::WaitUntil(t),
        None => ControlFlow::Wait,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            scheduled_wake(
                false,
                false,
                requested_repaint_delay(scheduled),
                now
            ),
            ScheduledWake::RepaintAt(now)
        );
    }
}
