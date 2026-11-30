# MistTerm patch on eframe 0.37.0

Upstream crate: `eframe 0.37.0` (egui 0.37 stack).

Changed files:

- `src/native/run.rs` (Linux first-screen / LogicOnly / WakeUntil)
- `src/native/repaint_schedule.rs` (timer policy + unit tests)
- `src/native/glow_integration.rs` / `src/native/wgpu_integration.rs` (pass result)

## Why

`Context::request_repaint()` only schedules `UserEvent::RequestRepaint`, which
eventually calls `Window::request_redraw()`. A Full `App::ui` + paint pass
runs only when winit delivers `WindowEvent::RedrawRequested`.

On Wayland, `RedrawRequested` is withheld while a frame callback is in flight
(`winit` `frame_callback_state == Requested`). `pre_present_notify` after the
Connected/green-dot frame requests that callback. If the compositor is late or
withholds it, the next `request_redraw` does not emit `RedrawRequested`.

eframe 0.37 waits `MISSED_REDRAW_TIMEOUT` (250ms) and then, upstream, runs
`PassMode::LogicOnly`. A previous MistTerm patch ran `PassMode::Full` instead
for a visible window. That only helps if the event loop actually wakes and
hits that branch.

Two holes kept the loop asleep on `ControlFlow::Wait` instead:

1. `run_ui_and_paint` returned `EventResult::Wait` after every pass, ignoring
   `ViewportOutput::repaint_delay` ("we listened to the repaint callback
   instead"). The callback is a `UserEvent` processed in a later iteration.
   If it is dropped as outdated (`current_pass_nr` is more than one ahead of
   the request, which a two-pass `max_passes = 2` frame can do), no
   `WaitUntil` is armed.
2. `request_repaint_after(16ms)` after `request_repaint()` is a no-op in egui:
   the callback fires only when the new delay is strictly less than the one
   already scheduled, and `request_repaint()` has already set delay 0.
   Direct `Window::request_redraw()` from the app also does not insert a
   `windows_redraw_deadlines` entry.

Bitwise-identical 8s frames (no cursor blink) and `x` with no echo until
Enter match a sleeping loop better than Full or even LogicOnly every 250ms.
`x` and Enter take the same `egui-winit` path (`EventResponse { repaint: true }`);
neither key itself runs a Full pass. Why Enter sometimes coincides with a
present is unproven in this code (possible later `RedrawRequested` from IME,
expose, or a surface commit).

## Change

- After a logic or Full pass, honor the requested repaint delay and return
  `EventResult::RepaintAt` so `check_redraw_requests` arms
  `ControlFlow::WaitUntil` in the same stack, without waiting for a UserEvent.
  Immediate or ≤16ms requests are due now.
- When `request_redraw` is issued for a visible window, the Full fallback
  deadline is 16ms (not 250ms). If `RedrawRequested` still does not arrive,
  the overdue branch runs `PassMode::Full` for a visible window (unchanged
  policy) and `LogicOnly` if hidden or minimized.
- Hidden/minimized windows keep their delay and the 100ms throttle; they do
  not get a 16ms hot loop.

Do not treat a box already-paints result as proof this path is unused: some
displays deliver `RedrawRequested` immediately and never enter the overdue
branch. The unit tests in `repaint_schedule.rs` cover the withheld-redraw
timer policy without a compositor.
