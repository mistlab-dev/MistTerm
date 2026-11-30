# MistTerm patch on eframe 0.37.0

Upstream crate: `eframe 0.37.0` (egui 0.37 stack).

Changed files:

- `src/native/run.rs` (Linux first-screen / LogicOnly)

## Why

`Context::request_repaint()` only schedules `Window::request_redraw()`. A Full
`App::ui` + paint pass runs only when winit delivers `WindowEvent::RedrawRequested`.

On Wayland (and some compositors), `RedrawRequested` waits for a frame callback.
If that callback is late or withheld, eframe 0.37 waits `MISSED_REDRAW_TIMEOUT`
(250ms) and then runs `PassMode::LogicOnly`: `App::logic` only, no egui pass, no
paint (egui#5136, #8326). Upstream does this because presenting a hidden window
could block. Glow already uses `SwapInterval::DontWait` on Wayland, so a visible
window should not hang on swap.

For MistTerm this meant: after the first Full frame that painted SSH Connected
and the green tab dots, later prompt bytes could be drained in `App::logic`
(2301565) but never painted. Timed screenshots stayed bitwise identical. A
keypress does not itself run Full — `egui-winit` only sets `EventResponse.repaint`
and eframe schedules another `request_redraw()`. `run_logic` does not apply new
input events to `Context`; they sit in `pending_raw_input` until a Full pass.
`TerminalView::capture_inline_input` only runs in `show()`, so `x` is not sent
to the PTY and has no echo until a Full pass finally happens.

## Change

When a `RedrawRequested` deadline expires, run `PassMode::Full` if the window
is visible (not `is_invisible_or_minimized`). Hidden or minimized windows keep
the upstream `LogicOnly` path.

Do not treat a box already-paints result as proof this path is unused: some
displays deliver `RedrawRequested` immediately and never enter the overdue
branch.
