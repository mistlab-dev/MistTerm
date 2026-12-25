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
- That due-path Full must not run from `WinitAppWrapper::new_events` *or*
  from `handle_event_result` mid-batch. winit calls `new_events` at the
  *start* of an iteration, then delivers this iteration's `WindowEvent`s
  and `UserEvent`s (each of which ends in `handle_event_result`), then
  `about_to_wait`. A due Full in `new_events` or mid-batch paints without
  the clicks and keys still queued for this iteration.
  `356ef84` moved the check out of `new_events`, but that was not enough:
  `handle_event_result` still presented when a timer or
  `UserEvent::RequestRepaint` was due, before remaining window events.
  `new_events` may still log `ResumeTimeReached`. `handle_event_result`
  may still arm `WaitUntil`. Only `WinitAppWrapper::about_to_wait` runs
  the due-path Full, after those events have been delivered into pending
  input. `EframeWinitApplication::about_to_wait` already forwarded to the
  wrapper; the wrapper implements it.
- A Full pass almost always ends with delay 0 (`request_repaint` sets
  `outstanding = 1` and posts `UserEvent::RequestRepaint { when: now }`).
  Running Full again in the same stack would recurse. After a present,
  the next *self-wake* is delayed by at least 16ms
  (`throttle_visible_repaint_at` / `windows_not_before`). That floor is
  durable across iterations: the already-queued delay-0 `UserEvent` must
  not `min()` it away and immediately Full again, or an idle welcome
  becomes a permanent ~144 fps paint-rate loop (official 1.3.24 /
  `3bba1c9` did not self-present on this path and did not spin). If this
  iteration already presented and a click, key, IME, scroll, or touch
  arrives after that present, `about_to_wait` still runs one trailing
  Full so the throttle does not drop that pending input. Pointer motion
  or the pointer merely sitting over the window does not bypass the
  floor.
- Hidden/minimized windows keep their delay and the 100ms throttle; they
  do not get a 16ms hot loop.

`1fd7466` still did not call `Window::request_redraw()` on the due visible
path. Official 1.3.24 (stock eframe 0.37) always does: a `UserEvent` after
the Connected-time Full goes through `check_redraw_requests`, which queues
`RedrawRequested`. On X11 that event is dispatched later in the same
iteration (after user events, before `about_to_wait`), and that is the
present path official still uses to paint the first-screen prompt on the
product display. Without `request_redraw`, the due-path / trailing Full in
`about_to_wait` either never runs or presents off `RedrawRequested`; on
some displays that later frame is not shown (8s-dark pane, typing `x`
changes no pixels, Enter later unfreezes via a real `RedrawRequested`).

This head restores official `request_redraw` when a shown frame is wanted
(`new_events` and mid-batch `handle_event_result`), without Full-presenting
there. `about_to_wait` may still Full-present if `RedrawRequested` was
withheld (Wayland frame callback in flight). It does not also queue
`request_redraw`, which would Full again immediately on a display that
delivers the event at once. The 16ms floor still suppresses both
`request_redraw` and self-present after a present when there is no
unconsumed click/key, so a delay-0 `UserEvent` cannot restart the ~144 fps
welcome loop.

Do not treat a box already-paints result as proof this path is unused: some
displays deliver `RedrawRequested` immediately and never need the timer-wake
Full path. The unit tests in `repaint_schedule.rs` cover the withheld-redraw
policy (due visible time runs Full; same-stack delay 0 is throttled; due Full
must not run in `new_events` or mid-batch `handle_event_result` and must run
after window events, in `about_to_wait`; a delay-0 UserEvent after a present
does not bypass the 16ms floor, including by `request_redraw`; mid-batch and
`new_events` request a redraw when a shown frame is wanted but do not
present; `about_to_wait` may present but must not queue another redraw;
unconsumed click/key input after a present still gets a trailing Full) without
a compositor.

## #571 Idle 45-60fps repaint loop fix

Previously, when `new_events` or mid-batch `handle_event_result` called
`request_window_redraw`, it also wrote `Instant::now()` back into
`windows_next_repaint_times` so `about_to_wait` would Full-present if
`RedrawRequested` was withheld. When `RedrawRequested` *did* arrive in the
same iteration, `mark_presented` left that stale `Instant::now()` in
`windows_next_repaint_times`, and `EventResult::RepaintAt` merged the app's
real next delay (e.g. 265ms cursor blink or 5s idle self-heal) with
`min(stale_now, future)`, swallowing the long delay and turning every visible
idle window (foreground or background) into a permanent 16ms (45-60fps) loop.

Fix:
- Track the same-iteration withheld-`RedrawRequested` fallback in a dedicated
  `windows_pending_fallback_present: HashSet<WindowId>` instead of writing
  `Instant::now()` into `windows_next_repaint_times`. `mark_presented` clears
  it when `RedrawRequested` arrives, and `about_to_wait` drains it if
  `RedrawRequested` was withheld, preserving first-screen / keypress / ZMODEM
  timely rendering on both X11/macOS and Wayland.
- Record `windows_last_presented_at` in `mark_presented`, clear any
  `windows_next_repaint_times` entry `<= presented_at`, and merge
  `EventResult::RepaintAt` via `merge_repaint_at` which ignores stale instants
  `<= last_presented_at`.
- Track `WindowEvent::Occluded` in `windows_occluded` so completely occluded
  windows use the hidden/minimized 100ms throttle (with `.max(next_paint)`
  instead of `.min(next_paint)`) and immediately repaint when uncovered.
