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
- When that timer (or a `UserEvent::RequestRepaint`) is due for a *visible*
  window, the event loop runs `PassMode::Full` and presents itself. It does
  **not** only call `Window::request_redraw()` and wait for a compositor
  `RedrawRequested`. That is the path that stays dark when Wayland holds a
  frame callback (`frame_callback_state == Requested` → winit returns
  `None` instead of `RedrawRequested`).
- That due-path Full must not run from `WinitAppWrapper::new_events`.
  winit calls `new_events` at the *start* of an iteration, before this
  iteration's `WindowEvent`s. A `ResumeTimeReached` wake that presents
  there paints without the clicks and keys already queued for this
  iteration; `handle_event_result` then throttles the follow-up wake, so
  the input is eaten. `new_events` may still log `ResumeTimeReached`.
  `WinitAppWrapper::about_to_wait` (which upstream left as the default
  no-op) is where `check_redraw_requests` runs, after those events have
  been delivered into pending input. `EframeWinitApplication::about_to_wait`
  already forwarded to the wrapper; the wrapper now implements it.
- A Full pass almost always ends with delay 0 (`request_repaint` sets
  `outstanding = 1`). Running Full again in the same stack would recurse.
  If this stack already presented the window, the next wake is delayed by
  at least 16ms (`throttle_visible_repaint_at`). That is a throttle, not a
  paint.
- Hidden/minimized windows keep their delay and the 100ms throttle; they
  do not get a 16ms hot loop.

Do not treat a box already-paints result as proof this path is unused: some
displays deliver `RedrawRequested` immediately and never need the timer-wake
Full path. The unit tests in `repaint_schedule.rs` cover the withheld-redraw
policy (due visible time runs Full; same-stack delay 0 is throttled; due Full
must not run in `new_events` and must run after window events, in
`about_to_wait`) without a compositor.
