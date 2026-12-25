use core::time::Duration;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use winit::{
    application::ApplicationHandler,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::WindowId,
};

use ahash::HashMap;

use super::winit_integration::{UserEvent, WinitApp};
use crate::{
    Result, epi,
    native::{
        event_loop_context,
        repaint_schedule::{
            control_flow_from_next_wake, due_visible_wake,
            input_bypasses_present_throttle, may_present_due_full, merge_repaint_at,
            overdue_pass_mode, throttle_visible_repaint_at, visible_redraw_deadline,
            EventLoopPhase, InteractiveInput,
        },
        winit_integration::{EventResult, PassMode, is_invisible_or_minimized},
    },
};

/// Event-loop liveness for the app hang watchdog (#571).
///
/// `0` means the loop is idle in the OS wait: no frame is being drawn and no
/// event is being handled, so a long gap is scheduled sleep, not a hang.
/// A non-zero value is the unix-ms instant when the current busy period began.
/// Later events in the same busy period do not reset the clock, so a main
/// thread stuck inside a frame or event handler stays busy and can be detected.
static EVENT_LOOP_BUSY_SINCE_MS: AtomicU64 = AtomicU64::new(0);
static EVENT_LOOP_LIVENESS_STARTED: AtomicU64 = AtomicU64::new(0);

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1)
        .max(1)
}

fn note_event_loop_busy() {
    EVENT_LOOP_LIVENESS_STARTED.store(1, Ordering::Relaxed);
    let now = unix_ms_now();
    let _ = EVENT_LOOP_BUSY_SINCE_MS.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
}

fn note_event_loop_idle() {
    EVENT_LOOP_LIVENESS_STARTED.store(1, Ordering::Relaxed);
    EVENT_LOOP_BUSY_SINCE_MS.store(0, Ordering::Relaxed);
}

/// `None` until the native event loop has started handling events.
/// `Some(0)` while the loop is idle waiting.
/// `Some(started_ms)` while a frame or event is being processed.
pub fn event_loop_busy_since_ms() -> Option<u64> {
    if EVENT_LOOP_LIVENESS_STARTED.load(Ordering::Relaxed) == 0 {
        None
    } else {
        Some(EVENT_LOOP_BUSY_SINCE_MS.load(Ordering::Relaxed))
    }
}

/// Minimum interval between repaints for invisible windows.
///
/// On Windows, invisible windows don't receive `RedrawRequested` events,
/// so we throttle their repaints to avoid busy-looping while still
/// processing viewport commands like `Visible(true)`.
/// See <https://github.com/emilk/egui/issues/7776>.
const INVISIBLE_WINDOW_REPAINT_INTERVAL: Duration = Duration::from_millis(100);

/// Upstream waits 250ms for `RedrawRequested` before running `PassMode::LogicOnly`.
/// Visible windows in this fork instead use
/// [`super::repaint_schedule::VISIBLE_REDRAW_FALLBACK`] (16ms) and run Full when
/// the deadline expires. See `MISTTERM_PATCH.md` and <https://github.com/emilk/egui/issues/5136>.

// ----------------------------------------------------------------------------
fn create_event_loop(native_options: &mut epi::NativeOptions) -> Result<EventLoop<UserEvent>> {
    #[cfg(target_os = "android")]
    use winit::platform::android::EventLoopBuilderExtAndroid as _;

    profiling::function_scope!();
    let mut builder = winit::event_loop::EventLoop::with_user_event();

    #[cfg(target_os = "android")]
    let mut builder =
        builder.with_android_app(native_options.android_app.take().ok_or_else(|| {
            crate::Error::AppCreation(Box::from(
                "`NativeOptions` is missing required `android_app`",
            ))
        })?);

    if let Some(hook) = core::mem::take(&mut native_options.event_loop_builder) {
        hook(&mut builder);
    }

    profiling::scope!("EventLoopBuilder::build");
    Ok(builder.build()?)
}

/// Access a thread-local event loop.
///
/// We reuse the event-loop so we can support closing and opening an eframe window
/// multiple times. This is just a limitation of winit.
#[cfg(not(target_os = "ios"))]
fn with_event_loop<R>(
    mut native_options: epi::NativeOptions,
    f: impl FnOnce(&mut EventLoop<UserEvent>, epi::NativeOptions) -> R,
) -> Result<R> {
    thread_local!(static EVENT_LOOP: core::cell::RefCell<Option<EventLoop<UserEvent>>> = const { core::cell::RefCell::new(None) });

    EVENT_LOOP.with(|event_loop| {
        // Since we want to reference NativeOptions when creating the EventLoop we can't
        // do that as part of the lazy thread local storage initialization and so we instead
        // create the event loop lazily here
        let mut event_loop_lock = event_loop.borrow_mut();
        let event_loop = if let Some(event_loop) = &mut *event_loop_lock {
            event_loop
        } else {
            event_loop_lock.insert(create_event_loop(&mut native_options)?)
        };
        Ok(f(event_loop, native_options))
    })
}

/// Wraps a [`WinitApp`] to implement [`ApplicationHandler`]. This handles redrawing, exit states, and
/// some events, but otherwise forwards events to the [`WinitApp`].
struct WinitAppWrapper<T: WinitApp> {
    windows_next_repaint_times: HashMap<WindowId, Instant>,

    /// Windows we asked to redraw, and when to give up waiting for their `RedrawRequested`.
    windows_redraw_deadlines: HashMap<WindowId, Instant>,

    /// Windows that already ran a Full present in the current event-handler
    /// stack. Their delay-0 follow-up is throttled instead of re-entering Full.
    windows_just_painted: HashSet<WindowId>,

    /// Earliest instant at which the due-path may self-present this window
    /// again, unless unconsumed click/key input arrived after the last present.
    /// Survives across iterations so a delay-0 `UserEvent` cannot undo the
    /// 16ms throttle with `min(when, now)`.
    windows_not_before: HashMap<WindowId, Instant>,

    /// Timestamp when each window last started a Full present. Used to discard
    /// stale `RepaintAt` instants (`<= last_presented_at`) so they cannot
    /// swallow the app's real next delay via `min()`.
    windows_last_presented_at: HashMap<WindowId, Instant>,

    /// Visible windows for which we called `request_redraw()` earlier in the
    /// *current* event-loop iteration. Cleared by `mark_presented` when
    /// `RedrawRequested` arrives, or drained in `about_to_wait` as a fallback
    /// Full present if the compositor withheld `RedrawRequested`. Never stored
    /// in `windows_next_repaint_times`.
    windows_pending_fallback_present: HashSet<WindowId>,

    /// Windows currently reported as completely occluded via
    /// `WindowEvent::Occluded(true)`. Treated like hidden/minimized windows
    /// for repaint throttling until uncovered.
    windows_occluded: HashSet<WindowId>,

    /// Click / key / IME / scroll / touch arrived since this window was last
    /// presented. `about_to_wait` may Full despite the 16ms floor so that
    /// input is not left sitting in pending until a wake that never comes.
    windows_unconsumed_input: HashSet<WindowId>,

    /// `check_redraw_requests` re-enters via `handle_event_result`. Depth 1
    /// applies the visible-window 16ms throttle and then clears
    /// `windows_just_painted`.
    redraw_check_depth: u32,

    winit_app: T,
    return_result: Result<(), crate::Error>,
    run_and_return: bool,
}

fn interactive_input_kind(event: &winit::event::WindowEvent) -> InteractiveInput {
    use winit::event::WindowEvent;
    match event {
        WindowEvent::MouseInput { .. } => InteractiveInput::PointerButton,
        WindowEvent::KeyboardInput { .. } => InteractiveInput::Key,
        WindowEvent::Ime(_) => InteractiveInput::Ime,
        WindowEvent::MouseWheel { .. } => InteractiveInput::Scroll,
        WindowEvent::Touch { .. } => InteractiveInput::Touch,
        WindowEvent::CursorMoved { .. } => InteractiveInput::CursorMove,
        _ => InteractiveInput::Other,
    }
}

impl<T: WinitApp> WinitAppWrapper<T> {
    fn new(winit_app: T, run_and_return: bool) -> Self {
        Self {
            windows_next_repaint_times: HashMap::default(),
            windows_redraw_deadlines: HashMap::default(),
            windows_just_painted: HashSet::new(),
            windows_not_before: HashMap::default(),
            windows_last_presented_at: HashMap::default(),
            windows_pending_fallback_present: HashSet::new(),
            windows_occluded: HashSet::new(),
            windows_unconsumed_input: HashSet::new(),
            redraw_check_depth: 0,
            winit_app,
            return_result: Ok(()),
            run_and_return,
        }
    }

    fn handle_event_result(
        &mut self,
        event_loop: &ActiveEventLoop,
        event_result: Result<EventResult>,
    ) {
        let mut exit = false;
        let mut save = false;

        log::trace!("event_result: {event_result:?}");

        let mut event_result = event_result;

        if cfg!(target_os = "windows")
            && let Ok(EventResult::RepaintNow(window_id)) = event_result
        {
            log::trace!("RepaintNow of {window_id:?}");
            self.windows_next_repaint_times
                .insert(window_id, Instant::now());

            // Fix flickering on Windows, see https://github.com/emilk/egui/pull/2280
            event_result = self
                .winit_app
                .run_ui_and_paint(event_loop, window_id, PassMode::Full);
        }

        let combined_result = event_result.map(|event_result| match event_result {
            EventResult::Wait => {
                event_loop.set_control_flow(ControlFlow::Wait);
                event_result
            }
            EventResult::RepaintNow(window_id) => {
                log::trace!("RepaintNow of {window_id:?}");
                self.windows_next_repaint_times
                    .insert(window_id, Instant::now());
                event_result
            }
            EventResult::RepaintNext(window_id) => {
                log::trace!("RepaintNext of {window_id:?}");
                self.windows_next_repaint_times
                    .insert(window_id, Instant::now());
                event_result
            }
            EventResult::RepaintAt(window_id, repaint_time) => {
                let existing = self.windows_next_repaint_times.get(&window_id).copied();
                let last_presented_at = self.windows_last_presented_at.get(&window_id).copied();
                match merge_repaint_at(existing, repaint_time, last_presented_at) {
                    Some(next) => {
                        self.windows_next_repaint_times.insert(window_id, next);
                    }
                    None => {
                        self.windows_next_repaint_times.remove(&window_id);
                    }
                }
                event_result
            }
            EventResult::Save => {
                save = true;
                event_result
            }
            EventResult::Exit => {
                exit = true;
                event_result
            }
            EventResult::CloseRequested => {
                // The windows need to be dropped whilst the event loop is running to allow for proper cleanup.
                self.winit_app.save_and_destroy();
                event_result
            }
        });

        if let Err(err) = combined_result {
            log::error!("Exiting because of error: {err}");
            exit = true;
            self.return_result = Err(err);
        }

        if save {
            log::debug!("Received an EventResult::Save - saving app state");
            self.winit_app.save();
        }

        if exit {
            if self.run_and_return {
                log::debug!("Asking to exit event loop…");
                event_loop.exit();
            } else {
                log::debug!("Quitting - saving app state…");
                self.winit_app.save_and_destroy();

                log::debug!("Exiting with return code 0");

                std::process::exit(0);
            }
        }

        // Arm WaitUntil and, if a shown frame is wanted, official
        // request_redraw. A due Full here would run mid-batch, before
        // remaining WindowEvents, and a delay-0 UserEvent must not undo
        // the 16ms throttle (including by request_redraw).
        self.check_redraw_requests(event_loop, EventLoopPhase::HandleEventResult);
    }

    fn is_window_hidden_or_occluded(
        &self,
        window_id: WindowId,
        window: &winit::window::Window,
    ) -> bool {
        is_invisible_or_minimized(window) || self.windows_occluded.contains(&window_id)
    }

    fn mark_presented(&mut self, window_id: WindowId) {
        let presented_at = Instant::now();
        self.windows_last_presented_at
            .insert(window_id, presented_at);
        self.windows_just_painted.insert(window_id);
        self.windows_redraw_deadlines.remove(&window_id);
        self.windows_pending_fallback_present.remove(&window_id);
        self.windows_unconsumed_input.remove(&window_id);
        if self
            .windows_next_repaint_times
            .get(&window_id)
            .is_some_and(|t| *t <= presented_at)
        {
            self.windows_next_repaint_times.remove(&window_id);
        }
        self.windows_not_before
            .insert(window_id, visible_redraw_deadline(presented_at));
    }

    fn note_window_input(&mut self, window_id: WindowId, event: &winit::event::WindowEvent) {
        if input_bypasses_present_throttle(interactive_input_kind(event)) {
            self.windows_unconsumed_input.insert(window_id);
        }
    }

    /// Official 1.3.24 wake: queue `RedrawRequested` and arm a short Full
    /// fallback if the compositor does not deliver it. Must not be used to
    /// bypass the 16ms post-present floor (see `due_visible_wake`).
    fn request_window_redraw(&mut self, window_id: WindowId, now: Instant) {
        if let Some(window) = self.winit_app.window(window_id) {
            log::trace!("request_redraw for {window_id:?}");
            window.request_redraw();
            let deadline = visible_redraw_deadline(now);
            self.windows_redraw_deadlines
                .entry(window_id)
                .and_modify(|t| *t = (*t).min(deadline))
                .or_insert(deadline);
        }
    }

    fn check_redraw_requests(&mut self, event_loop: &ActiveEventLoop, phase: EventLoopPhase) {
        self.redraw_check_depth = self.redraw_check_depth.saturating_add(1);
        let now = Instant::now();
        let allow_present = may_present_due_full(phase);

        let mut invisible_window_ids = Vec::new();
        let mut visible_due_ids = Vec::new();

        self.windows_next_repaint_times
            .retain(|window_id, repaint_time| {
                if now < *repaint_time {
                    return true; // not yet ready
                }

                if let Some(window) = self.winit_app.window(*window_id) {
                    // On Windows, invisible windows don't receive RedrawRequested
                    // events, so pending viewport commands (e.g. Visible(true)) would
                    // never be processed. We collect these windows to paint them
                    // directly below.
                    // See: https://github.com/emilk/egui/issues/5229
                    if is_invisible_or_minimized(&window)
                        || self.windows_occluded.contains(window_id)
                    {
                        invisible_window_ids.push(*window_id);
                    } else {
                        // Do not only request_redraw() here. On Wayland, a
                        // preceding pre_present_notify leaves
                        // frame_callback_state == Requested, and winit then
                        // withholds RedrawRequested. The timer / UserEvent
                        // that woke us must itself run Full and present —
                        // but only from about_to_wait, after this iteration's
                        // remaining WindowEvents have gone into pending.
                        visible_due_ids.push(*window_id);
                    }
                } else {
                    log::trace!("No window found for {window_id:?}");
                }
                false
            });

        // A click or key may have arrived after a present (or after a
        // previous iteration whose 16ms floor is still active). Those
        // windows are not necessarily in visible_due_ids — the floor
        // reinserted a future time. Still present them from about_to_wait
        // so the throttle does not leave that input in pending.
        if allow_present {
            // Drain any same-iteration request_redraw() fallback whose
            // RedrawRequested was withheld by the compositor.
            let pending_fallback: Vec<WindowId> =
                self.windows_pending_fallback_present.drain().collect();
            for window_id in pending_fallback {
                if visible_due_ids.contains(&window_id) || invisible_window_ids.contains(&window_id)
                {
                    continue;
                }
                if let Some(window) = self.winit_app.window(window_id) {
                    if self.is_window_hidden_or_occluded(window_id, &window) {
                        invisible_window_ids.push(window_id);
                    } else {
                        visible_due_ids.push(window_id);
                    }
                }
            }

            let pending_input: Vec<WindowId> = self
                .windows_unconsumed_input
                .iter()
                .copied()
                .filter(|id| !visible_due_ids.contains(id) && !invisible_window_ids.contains(id))
                .collect();
            for window_id in pending_input {
                if let Some(window) = self.winit_app.window(window_id) {
                    if self.is_window_hidden_or_occluded(window_id, &window) {
                        invisible_window_ids.push(window_id);
                    } else {
                        visible_due_ids.push(window_id);
                    }
                }
            }
        }

        // Visible windows whose repaint time is due. Official 1.3.24 always
        // called request_redraw() here and painted on RedrawRequested — the
        // path that still self-wakes the first-screen prompt on the product
        // display. 1fd7466 only self-presented from about_to_wait and never
        // requested a redraw, so that official wake was lost.
        //
        // Mid-batch / new_events: request_redraw only (X11 delivers
        // RedrawRequested later in this same iteration). about_to_wait:
        // Full-present as a fallback if RedrawRequested was withheld.
        // Hidden/minimized windows keep the existing 100ms Full path below.
        for window_id in &visible_due_ids {
            let wake = due_visible_wake(
                phase,
                self.windows_just_painted.contains(window_id),
                self.windows_not_before.get(window_id).copied(),
                Some(Instant::now()),
                self.windows_unconsumed_input.contains(window_id),
            );
            if wake.request_redraw {
                self.request_window_redraw(*window_id, Instant::now());
            }
            if wake.present_full {
                self.mark_presented(*window_id);
                log::trace!("repaint time is due for {window_id:?}: running Full");
                let event_result =
                    self.winit_app
                        .run_ui_and_paint(event_loop, *window_id, PassMode::Full);
                self.handle_event_result(event_loop, event_result);
            } else if wake.request_redraw {
                // Record a same-iteration fallback flag so about_to_wait can
                // Full-present if the compositor withholds RedrawRequested.
                // Do NOT write Instant::now() back into windows_next_repaint_times:
                // doing so would cause RepaintAt's min() after RedrawRequested
                // to swallow the app's real long delay and spin at 45-60fps.
                self.windows_pending_fallback_present.insert(*window_id);
            } else {
                let floor = self
                    .windows_not_before
                    .get(window_id)
                    .copied()
                    .unwrap_or_else(|| throttle_visible_repaint_at(now, Instant::now()));
                let not_before = throttle_visible_repaint_at(floor, Instant::now());
                self.windows_next_repaint_times
                    .entry(*window_id)
                    .and_modify(|t| *t = not_before)
                    .or_insert(not_before);
            }
        }

        // Paint invisible windows directly, since they won't receive
        // RedrawRequested events on Windows. This ensures that viewport
        // commands like Visible(true) are still processed. Defer to
        // about_to_wait when we are mid-batch so we do not present ahead
        // of remaining events for a window that becomes visible mid-loop.
        for window_id in &invisible_window_ids {
            if !allow_present {
                let next_paint = Instant::now() + INVISIBLE_WINDOW_REPAINT_INTERVAL;
                self.windows_next_repaint_times
                    .entry(*window_id)
                    .and_modify(|t| *t = (*t).min(next_paint))
                    .or_insert(now);
                continue;
            }
            let event_result =
                self.winit_app
                    .run_ui_and_paint(event_loop, *window_id, PassMode::Full);
            self.handle_event_result(event_loop, event_result);
        }

        // Throttle any already-scheduled repaints for invisible windows
        // to avoid busy-looping. If no repaint was requested by the app,
        // the window will simply sleep.
        // See: https://github.com/emilk/egui/issues/7776
        if !invisible_window_ids.is_empty() {
            let next_paint = Instant::now() + INVISIBLE_WINDOW_REPAINT_INTERVAL;
            for window_id in &invisible_window_ids {
                self.windows_next_repaint_times
                    .entry(*window_id)
                    .and_modify(|t| *t = (*t).max(next_paint));
            }
        }

        // Keep the app logic running for windows whose `RedrawRequested` is overdue,
        // e.g. because the compositor withholds frame callbacks from a hidden window.
        let overdue_window_ids: Vec<WindowId> = self
            .windows_redraw_deadlines
            .iter()
            .filter(|(_, deadline)| **deadline <= now)
            .map(|(window_id, _)| *window_id)
            .collect();
        for window_id in overdue_window_ids {
            if !allow_present {
                // Keep the deadline; about_to_wait will present.
                continue;
            }
            // `handle_event_result` re-enters `check_redraw_requests`, which may already
            // have handled this window, so only run it if the deadline is still there:
            if self.windows_redraw_deadlines.remove(&window_id).is_some() {
                // Upstream always uses LogicOnly here, for compositors that withhold
                // frame callbacks from a hidden/covered window (egui#5136). That also
                // traps a *visible* window whose RedrawRequested is merely late:
                // App::logic keeps running (and can drain SSH into VTE) but App::ui
                // never paints, so the last Full frame stays on screen. Keyboard
                // events only schedule another request_redraw(), which can stay
                // overdue, so a key is held in pending_raw_input and never reaches
                // the UI pass.
                //
                // MistTerm: if the window is visible (not minimized / explicitly
                // hidden), run a Full pass when the deadline expires. Glow already
                // uses SwapInterval::DontWait on Wayland, so presenting should not
                // block. Hidden/minimized windows keep the upstream LogicOnly path.
                let hidden = self
                    .winit_app
                    .window(window_id)
                    .is_none_or(|window| self.is_window_hidden_or_occluded(window_id, &window));
                let mode = overdue_pass_mode(hidden);
                log::trace!("RedrawRequested is overdue for {window_id:?}: running {mode:?}");
                if hidden {
                    self.windows_just_painted.insert(window_id);
                } else {
                    self.mark_presented(window_id);
                }
                let event_result =
                    self.winit_app
                        .run_ui_and_paint(event_loop, window_id, mode);
                self.handle_event_result(event_loop, event_result);
            }
        }

        // Always set an explicit, sleeping control flow. Previously we only set
        // `WaitUntil` when a repaint was already scheduled, which meant that a
        // `ControlFlow::Poll` set earlier was never undone once the last timed
        // repaint had been consumed, leaving the loop spinning.
        // See https://github.com/emilk/egui/issues/8326.
        if self.redraw_check_depth == 1 {
            // A Full pass in this stack often returns RepaintAt(now) because
            // request_repaint() is delay 0. If we leave that in the map, the
            // next about_to_wait / WaitUntil(now) would immediately Full again
            // and spin. Clamp those times out by 16ms. Do not invent a wake
            // for a window that did not ask for another paint.
            let now = Instant::now();
            for window_id in &self.windows_just_painted {
                if let Some(t) = self.windows_next_repaint_times.get_mut(window_id) {
                    *t = throttle_visible_repaint_at(*t, now);
                }
            }
            // A delay-0 UserEvent may have written a past instant via
            // RepaintAt min(). If that stays in the map, ControlFlow::WaitUntil
            // is already due and the loop busy-wakes even when we refuse to
            // present. Clamp to the durable floor unless unconsumed input
            // still needs a trailing Full (about_to_wait will see it).
            for (window_id, t) in self.windows_next_repaint_times.iter_mut() {
                if self.windows_unconsumed_input.contains(window_id) {
                    continue;
                }
                if let Some(floor) = self.windows_not_before.get(window_id).copied() {
                    *t = (*t).max(floor);
                }
            }
            self.windows_just_painted.clear();
        }
        self.redraw_check_depth = self.redraw_check_depth.saturating_sub(1);

        let next_repaint_time = core::iter::chain(
            self.windows_next_repaint_times.values(),
            self.windows_redraw_deadlines.values(),
        )
        .min()
        .copied();
        event_loop.set_control_flow(control_flow_from_next_wake(next_repaint_time));
    }
}

impl<T: WinitApp> ApplicationHandler<UserEvent> for WinitAppWrapper<T> {
    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        note_event_loop_busy();
        profiling::scope!("Event::Suspended");

        event_loop_context::with_event_loop_context(event_loop, move || {
            let event_result = self.winit_app.suspended(event_loop);
            self.handle_event_result(event_loop, event_result);
        });
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        note_event_loop_busy();
        profiling::scope!("Event::Resumed");

        // Nb: Make sure this guard is dropped after this function returns.
        event_loop_context::with_event_loop_context(event_loop, move || {
            let event_result = self.winit_app.resumed(event_loop);
            self.handle_event_result(event_loop, event_result);
        });
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        // On Mac, Cmd-Q we get here and then `run_app_on_demand` doesn't return (despite its name),
        // so we need to save state now:
        log::debug!("Received Event::LoopExiting - saving app state…");
        event_loop_context::with_event_loop_context(event_loop, move || {
            self.winit_app.save_and_destroy();
        });
    }

    fn device_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        device_id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        note_event_loop_busy();
        profiling::function_scope!(egui_winit::short_device_event_description(&event));

        // Nb: Make sure this guard is dropped after this function returns.
        event_loop_context::with_event_loop_context(event_loop, move || {
            let event_result = self.winit_app.device_event(event_loop, device_id, event);
            self.handle_event_result(event_loop, event_result);
        });
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        note_event_loop_busy();
        profiling::function_scope!(match &event {
            UserEvent::RequestRepaint { .. } => "UserEvent::RequestRepaint",
            #[cfg(feature = "accesskit")]
            UserEvent::AccessKitActionRequest(_) => "UserEvent::AccessKitActionRequest",
        });

        event_loop_context::with_event_loop_context(event_loop, move || {
            let event_result = match event {
                UserEvent::RequestRepaint {
                    when,
                    cumulative_pass_nr,
                    viewport_id,
                } => {
                    let current_pass_nr = self
                        .winit_app
                        .egui_ctx()
                        .map_or(0, |ctx| ctx.cumulative_pass_nr_for(viewport_id));
                    if current_pass_nr == cumulative_pass_nr
                        || current_pass_nr == cumulative_pass_nr + 1
                    {
                        log::trace!("UserEvent::RequestRepaint scheduling repaint at {when:?}");
                        if let Some(window_id) =
                            self.winit_app.window_id_from_viewport_id(viewport_id)
                        {
                            // Throttle repaints for invisible windows to prevent
                            // high CPU usage on Windows.
                            // See: https://github.com/emilk/egui/issues/7776
                            let when = if let Some(window) = self.winit_app.window(window_id)
                                && self.is_window_hidden_or_occluded(window_id, &window)
                            {
                                when.max(Instant::now() + INVISIBLE_WINDOW_REPAINT_INTERVAL)
                            } else {
                                when
                            };
                            Ok(EventResult::RepaintAt(window_id, when))
                        } else {
                            Ok(EventResult::Wait)
                        }
                    } else {
                        log::trace!("Got outdated UserEvent::RequestRepaint");
                        Ok(EventResult::Wait) // old request - we've already repainted
                    }
                }
                #[cfg(feature = "accesskit")]
                UserEvent::AccessKitActionRequest(request) => {
                    self.winit_app.on_accesskit_event(request)
                }
            };
            self.handle_event_result(event_loop, event_result);
        });
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: winit::event::StartCause) {
        note_event_loop_busy();
        if let winit::event::StartCause::ResumeTimeReached { .. } = cause {
            log::trace!("Woke up to check next_repaint_time");
        }
        // May request_redraw for a due visible window (official wake) so
        // X11 can dispatch RedrawRequested later in this iteration. Must
        // not Full-present here: WindowEvents are still queued.
        self.check_redraw_requests(event_loop, EventLoopPhase::NewEvents);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // All WindowEvents and UserEvents of this iteration have already
        // been delivered into pending input. A visible window whose
        // next-repaint instant is due presents itself here, so a compositor
        // that withholds RedrawRequested still self-wakes, but not ahead of
        // this iteration's input. If this iteration already presented and
        // a click or key arrived after that present, we Full once more so
        // the 16ms throttle cannot drop that pending input.
        self.check_redraw_requests(event_loop, EventLoopPhase::AboutToWait);
        // Iteration finished, including any fallback Full present. The loop is
        // about to sleep until the next event or timer, which is not a hang.
        note_event_loop_idle();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: winit::event::WindowEvent,
    ) {
        note_event_loop_busy();
        profiling::function_scope!(egui_winit::short_window_event_description(&event));

        // Nb: Make sure this guard is dropped after this function returns.
        event_loop_context::with_event_loop_context(event_loop, move || {
            let event_result = match event {
                winit::event::WindowEvent::RedrawRequested => {
                    self.mark_presented(window_id);
                    self.winit_app
                        .run_ui_and_paint(event_loop, window_id, PassMode::Full)
                }
                winit::event::WindowEvent::Occluded(is_occluded) => {
                    if is_occluded {
                        self.windows_occluded.insert(window_id);
                    } else if self.windows_occluded.remove(&window_id) {
                        // Window uncovered: drop any stale floor and ensure an immediate frame.
                        self.windows_not_before.remove(&window_id);
                        self.windows_next_repaint_times
                            .insert(window_id, Instant::now());
                    }
                    self.winit_app.window_event(event_loop, window_id, event)
                }
                _ => {
                    self.note_window_input(window_id, &event);
                    self.winit_app.window_event(event_loop, window_id, event)
                }
            };

            self.handle_event_result(event_loop, event_result);
        });
    }
}

#[cfg(not(target_os = "ios"))]
fn run_and_return(event_loop: &mut EventLoop<UserEvent>, winit_app: impl WinitApp) -> Result {
    use winit::platform::run_on_demand::EventLoopExtRunOnDemand as _;

    log::trace!("Entering the winit event loop (run_app_on_demand)…");

    let mut app = WinitAppWrapper::new(winit_app, true);
    event_loop.run_app_on_demand(&mut app)?;
    log::debug!("eframe window closed");
    app.return_result
}

fn run_and_exit(event_loop: EventLoop<UserEvent>, winit_app: impl WinitApp) -> Result {
    log::trace!("Entering the winit event loop (run_app)…");

    // When to repaint what window
    let mut app = WinitAppWrapper::new(winit_app, false);
    event_loop.run_app(&mut app)?;

    log::debug!("winit event loop unexpectedly returned");
    Ok(())
}

// ----------------------------------------------------------------------------

#[cfg(feature = "glow")]
pub fn run_glow(
    app_name: &str,
    mut native_options: epi::NativeOptions,
    egui_ctx: Option<egui::Context>,
    app_creator: epi::AppCreator<'_>,
) -> Result {
    use super::glow_integration::GlowWinitApp;

    #[cfg(not(target_os = "ios"))]
    if native_options.run_and_return {
        return with_event_loop(native_options, |event_loop, native_options| {
            let glow_eframe =
                GlowWinitApp::new(event_loop, app_name, native_options, egui_ctx, app_creator);
            run_and_return(event_loop, glow_eframe)
        })?;
    }

    let event_loop = create_event_loop(&mut native_options)?;
    let glow_eframe =
        GlowWinitApp::new(&event_loop, app_name, native_options, egui_ctx, app_creator);
    run_and_exit(event_loop, glow_eframe)
}

#[cfg(feature = "glow")]
pub fn create_glow<'a>(
    app_name: &str,
    native_options: epi::NativeOptions,
    app_creator: epi::AppCreator<'a>,
    event_loop: &EventLoop<UserEvent>,
) -> impl ApplicationHandler<UserEvent> + 'a {
    use super::glow_integration::GlowWinitApp;

    let glow_eframe = GlowWinitApp::new(event_loop, app_name, native_options, None, app_creator);
    WinitAppWrapper::new(glow_eframe, true)
}

// ----------------------------------------------------------------------------

#[cfg(feature = "wgpu_no_default_features")]
pub fn run_wgpu(
    app_name: &str,
    mut native_options: epi::NativeOptions,
    egui_ctx: Option<egui::Context>,
    app_creator: epi::AppCreator<'_>,
) -> Result {
    use super::wgpu_integration::WgpuWinitApp;

    #[cfg(not(target_os = "ios"))]
    if native_options.run_and_return {
        return with_event_loop(native_options, |event_loop, native_options| {
            let wgpu_eframe =
                WgpuWinitApp::new(event_loop, app_name, native_options, egui_ctx, app_creator);
            run_and_return(event_loop, wgpu_eframe)
        })?;
    }

    let event_loop = create_event_loop(&mut native_options)?;
    let wgpu_eframe =
        WgpuWinitApp::new(&event_loop, app_name, native_options, egui_ctx, app_creator);
    run_and_exit(event_loop, wgpu_eframe)
}

#[cfg(feature = "wgpu_no_default_features")]
pub fn create_wgpu<'a>(
    app_name: &str,
    native_options: epi::NativeOptions,
    app_creator: epi::AppCreator<'a>,
    event_loop: &EventLoop<UserEvent>,
) -> impl ApplicationHandler<UserEvent> + 'a {
    use super::wgpu_integration::WgpuWinitApp;

    let wgpu_eframe = WgpuWinitApp::new(event_loop, app_name, native_options, None, app_creator);
    WinitAppWrapper::new(wgpu_eframe, true)
}

// ----------------------------------------------------------------------------

/// A proxy to the eframe application that implements [`ApplicationHandler`].
///
/// This can be run directly on your own [`EventLoop`] by itself or with other
/// windows you manage outside of eframe.
pub struct EframeWinitApplication<'a> {
    wrapper: Box<dyn ApplicationHandler<UserEvent> + 'a>,
    control_flow: ControlFlow,
}

impl ApplicationHandler<UserEvent> for EframeWinitApplication<'_> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.wrapper.resumed(event_loop);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: winit::window::WindowId,
        event: winit::event::WindowEvent,
    ) {
        self.wrapper.window_event(event_loop, window_id, event);
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: winit::event::StartCause) {
        self.wrapper.new_events(event_loop, cause);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        self.wrapper.user_event(event_loop, event);
    }

    fn device_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        device_id: winit::event::DeviceId,
        event: winit::event::DeviceEvent,
    ) {
        self.wrapper.device_event(event_loop, device_id, event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.wrapper.about_to_wait(event_loop);
        self.control_flow = event_loop.control_flow();
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.wrapper.suspended(event_loop);
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.wrapper.exiting(event_loop);
    }

    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        self.wrapper.memory_warning(event_loop);
    }
}

impl<'a> EframeWinitApplication<'a> {
    pub(crate) fn new<T: ApplicationHandler<UserEvent> + 'a>(app: T) -> Self {
        Self {
            wrapper: Box::new(app),
            control_flow: ControlFlow::default(),
        }
    }

    /// Pump the `EventLoop` to check for and dispatch pending events to this application.
    ///
    /// Returns either the exit code for the application or the final state of the [`ControlFlow`]
    /// after all events have been dispatched in this iteration.
    ///
    /// This is useful when your [`EventLoop`] is not the main event loop for your application.
    /// See the `external_eventloop_async` example.
    #[cfg(not(target_os = "ios"))]
    pub fn pump_eframe_app(
        &mut self,
        event_loop: &mut EventLoop<UserEvent>,
        timeout: Option<core::time::Duration>,
    ) -> EframePumpStatus {
        use winit::platform::pump_events::{EventLoopExtPumpEvents as _, PumpStatus};

        match event_loop.pump_app_events(timeout, self) {
            PumpStatus::Continue => EframePumpStatus::Continue(self.control_flow),
            PumpStatus::Exit(code) => EframePumpStatus::Exit(code),
        }
    }
}

/// Either an exit code or a [`ControlFlow`] from the [`ActiveEventLoop`].
///
/// The result of [`EframeWinitApplication::pump_eframe_app`].
#[cfg(not(target_os = "ios"))]
pub enum EframePumpStatus {
    /// The final state of the [`ControlFlow`] after all events have been dispatched
    ///
    /// Callers should perform the action that is appropriate for the [`ControlFlow`] value.
    Continue(ControlFlow),

    /// The exit code for the application
    Exit(i32),
}
