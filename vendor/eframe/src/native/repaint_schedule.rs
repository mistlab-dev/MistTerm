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
    /// The run loop will `request_redraw` when this instant is due (the official
    /// 1.3.24 wake), and may Full-present from `about_to_wait` if
    /// `RedrawRequested` still does not arrive.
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
///
/// `356ef84` moved the due Full out of `new_events`, but that was not enough:
/// `handle_event_result` still called `check_redraw_requests` after every
/// event. A Full pass posts `UserEvent::RequestRepaint { when: now }`
/// (`request_repaint` delay 0). That event is typically the first event of
/// the *next* iteration, its `when` is already past, and `RepaintAt` is
/// merged with `min()`, which undoes the 16ms throttle. The due path then
/// Fulls before remaining `WindowEvent`s (clicks, keys) and repeats as fast
/// as paint+present (~144 fps on an idle welcome). Official 1.3.24 / `3bba1c9`
/// did not self-present on that path, so they did not spin on the same
/// display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DueVisibleAction {
    /// Run [`PassMode::Full`] and present from the timer / UserEvent path itself.
    RunFull,
    /// Already presented, or still inside the post-present floor; keep a
    /// `WaitUntil` at least [`VISIBLE_REDRAW_FALLBACK`] out.
    Throttle,
}

/// A winit `ApplicationHandler` callback in one event-loop iteration.
///
/// winit order: `new_events` → this iteration's `WindowEvent`s / `UserEvent`s
/// (each of which ends in `handle_event_result`) → `about_to_wait`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventLoopPhase {
    /// Start of the iteration, before this iteration's clicks, keys, and
    /// any `RedrawRequested` have been delivered into pending input.
    /// Referenced by policy tests; `new_events` itself no longer presents.
    #[allow(dead_code)]
    NewEvents,
    /// After a single event, while later events of this iteration may still
    /// be unprocessed.
    HandleEventResult,
    /// After every event of this iteration has been delivered.
    AboutToWait,
}

/// A timer-due visible Full may present only in [`EventLoopPhase::AboutToWait`].
/// `new_events` and mid-batch `handle_event_result` may arm `WaitUntil` but
/// must not present before the rest of this iteration's window events.
pub fn may_present_due_full(phase: EventLoopPhase) -> bool {
    matches!(phase, EventLoopPhase::AboutToWait)
}

/// Interactive input that must still reach a Full pass. Pointer motion alone
/// must not bypass the 16ms post-present floor: the pointer sitting over the
/// window (or hover/tooltip) is not a reason to spin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractiveInput {
    PointerButton,
    Key,
    Ime,
    Scroll,
    Touch,
    CursorMove,
    Other,
}

pub fn input_bypasses_present_throttle(kind: InteractiveInput) -> bool {
    matches!(
        kind,
        InteractiveInput::PointerButton
            | InteractiveInput::Key
            | InteractiveInput::Ime
            | InteractiveInput::Scroll
            | InteractiveInput::Touch
    )
}

#[allow(dead_code)] // kept for policy tests and the runnable copy in mistterm
pub fn due_visible_action(already_painted_this_stack: bool) -> DueVisibleAction {
    due_visible_action_detailed(already_painted_this_stack, None, None, false)
}

/// Decide whether a visible due-path Full should run.
///
/// `not_before` is the durable 16ms floor set when this window last presented.
/// A delay-0 `UserEvent` in the next iteration must not bypass it, or an idle
/// welcome becomes a permanent paint-rate loop.
///
/// `unconsumed_input_since_present` is the exception: if a click or key
/// arrived after that present (same iteration, or after a previous
/// iteration's present that has not yet been consumed), still run Full so
/// the 16ms throttle does not drop that input. Motion-only events do not
/// set this flag.
pub fn due_visible_action_detailed(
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

/// Whether to restore official `Window::request_redraw()` and/or run a
/// due-path Full present for a visible window whose next-repaint instant is due.
///
/// Official 1.3.24 (stock eframe 0.37) always called `request_redraw()` when
/// a visible window was due, then painted on the resulting `RedrawRequested`.
/// On X11 that event is dispatched later in the *same* iteration as a
/// `UserEvent` (after user events, before `about_to_wait`). 1fd7466 stopped
/// calling `request_redraw` on the due path and only self-presented from
/// `about_to_wait`. A present that is not on `RedrawRequested` is not shown
/// on some displays, and without `request_redraw` the later wake official
/// still gets never arrives — 8s-dark pane after the Connected-time Full,
/// typing `x` also has no shown present.
///
/// Mid-batch and `new_events` must still *not* Full-present (this iteration's
/// clicks and keys may not be in pending yet; a due Full there was also the
/// 144 fps welcome loop). They must still `request_redraw` when a shown frame
/// is wanted. `about_to_wait` may Full-present as a fallback if the
/// compositor withholds `RedrawRequested` (Wayland `frame_callback_state ==
/// Requested`). It must not *also* queue `request_redraw`, or the next
/// iteration would Full again immediately on displays that deliver the event
/// at once.
///
/// The 16ms floor still suppresses both actions after a present when there is
/// no unconsumed click/key, so a delay-0 `UserEvent` cannot restart a
/// paint-rate loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DueVisibleWake {
    pub request_redraw: bool,
    pub present_full: bool,
}

pub fn due_visible_wake(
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

/// After a visible window was just presented, do not honor a delay-0
/// `RepaintAt(now)` in the same stack. The next self-wake is at least
/// [`VISIBLE_REDRAW_FALLBACK`] later. Longer delays are left alone.
pub fn throttle_visible_repaint_at(when: Instant, now: Instant) -> Instant {
    when.max(visible_redraw_deadline(now))
}

/// Merge a newly scheduled `RepaintAt` instant with any existing scheduled
/// instant for the same window, ignoring stale instants at or before
/// `last_presented_at`.
///
/// A `request_redraw()` issued earlier in the same iteration or a
/// `UserEvent::RequestRepaint` queued before the frame started painting can
/// carry an instant `<= last_presented_at`. Merging that stale instant via
/// `min()` would swallow the app's real long delay (e.g. 265ms cursor blink or
/// 5s idle self-heal) and lock the loop into a permanent 16ms repaint cycle.
pub fn merge_repaint_at(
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
        // new_events is first, then mid-batch handle_event_result, then
        // about_to_wait after WindowEvents. The due Full belongs only in
        // the later phase — not in handle_event_result, where a delay-0
        // UserEvent would present before remaining clicks and keys.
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
        // Next iteration: just_painted is empty, but the 16ms floor from
        // the previous present must still hold, even if UserEvent.when is
        // already past. Otherwise delay-0 outstanding=1 becomes a paint-rate
        // loop. A later click/key (unconsumed input) may still present.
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
        // Same iteration: RedrawRequested (or an earlier mid-batch path)
        // already presented; a later click/key is still in pending. The
        // trailing about_to_wait Full must run despite the 16ms floor.
        // A second Full without new input must not recurse on delay 0.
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
        // Prompt-arrival UserEvent after the Connected-time Full (16ms floor
        // already elapsed): restore official request_redraw so X11 can emit
        // RedrawRequested later in this iteration. Do not Full mid-batch or
        // in new_events.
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
        // Fallback present only; do not queue another request_redraw here or
        // the next iteration would Full immediately on a display that
        // delivers RedrawRequested at once (~144 fps).
        assert!(!about.request_redraw);
        assert!(about.present_full);
    }

    #[test]
    fn delay_zero_user_event_inside_the_floor_does_not_request_redraw() {
        // Same 16ms floor as due Full: a delay-0 UserEvent right after a
        // present must not request_redraw, or welcome input-dead 144 fps
        // comes back on displays that deliver RedrawRequested immediately.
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
        // A real key still arms official request_redraw mid-batch, but does
        // not Full-present there.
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
        // RedrawRequested already ran Full in this iteration. A delay-0
        // follow-up must not queue another redraw.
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
        // Even an instant equal to presented_at is stale and must not swallow next_idle.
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
}
