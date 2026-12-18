# NSH notes

What we learned about NSH (Native Shell) by reading the installed CLI and the crate sources. Never write NSH APIs
from memory: check here, `nsh --help`, and the sources in `~/.cargo/registry/src/*/nsh-core-0.9.0` (and
`nsh-base-0.9.0`, `nsh-platform-windows-0.9.0`). Online docs: <https://nsh.dev>, model-readable at
<https://nsh.dev/llms.txt>.

## Version

- Installed CLI: **nsh 0.9.0** (scoop, `C:\Users\<you>\scoop\apps\nsh\current`). AGENTS.md said "about v0.1";
  it is much further along than that.
- crates.io already has **0.10.1** of `nsh-core`/`nsh-macros`/`nsh-testing`. The CLI's generated README says to keep
  the `nsh-*` crates at the CLI's version, because `nsh run`/`nsh test` build their runners from the same version.
  So we pin `=0.9.0`. Upgrading means `scoop update nsh` (owner's call) and bumping the pins together.
- The scoop install has no local docs besides `README.md`; the crate sources are the reference (well commented).

## What NSH is

- A cross-platform native UI framework: TSX on QuickJS, or **pure Rust** with no JS VM. We use the pure Rust mode
  (`nsh init --template rust`). Reactive model after Solid: `signal`, `memo`, effects, owners.
- Windows backend: Win32 windows, Direct2D drawing, DirectWrite text (`nsh-platform-windows`).
- Threads: `run_app` starts a UI thread (`nsh-ui`) for Win32; components, signals and handlers run on NSH's
  **engine thread**; the core sends "mount batches" to the UI thread. So our Rust UI code is already off the
  Win32 message loop, but long work in a handler still stalls the app's updates.

## Project layout and commands

- `crates/fs-app` is a Rust NSH app: `nsh.json` (`"rust": "."`, `"root": "App"`), `src/lib.rs` (root component
  `App`, registered with `#[native_module("fs-app/native")]`), `src/main.rs` (`nsh_platform_windows::run_app`).
- Run the app: `cargo run -p fs-app` (dev build; console shows logs with `$env:RUST_LOG='info'`).
  Release-profile builds use the Windows GUI subsystem (no console).
- `nsh run crates/fs-app`: dev host with rebuild-and-restart on Rust changes. Not tried yet (it builds another
  runner, ~7 min the first time); `cargo run -p fs-app` is the command we use.
- `nsh test`: runs `cargo test` of the crates, then `*.test.tsx` files headless (the Rust root is opened with
  `open(".")` from `nsh/test`; `app.texts()`, `app.press("Label")`). `nsh test nsh.json --trace` shows what the root
  mounts and each commit's time. We use plain `cargo test` for logic; headless NSH tests are for UI wiring.
- `AppOptions { trace, fps, .. }`: `fps: true` logs frame rate, frame phases, commits, CPU and memory once a second
  (log target `nsh::fps`). Use this for the M1 scrolling measurement.

## APIs we will need (from the sources, 0.9.0)

- Window: `nsh_core::element::desktop::window().id("main").content(|| ...)`. Quit: `desktop::quit()`.
- Layout: `view()` with Tailwind-style builder methods (`flex_1`, `p_6`, `gap_3`, `bg`, `text_color`) and
  `text(...)`. Theme colors from `nsh_base::theme()`.
- **Custom drawing: `canvas(painter)`** (`element/host.rs`). `Painter` records an HTML Canvas 2D subset (Rust
  names): `fill_style`, `fill_rect`, `stroke_rect`, `begin_path`/`move_to`/`line_to`, `clip`, `save`/`restore`,
  `translate`, `font`, `text_align`, `fill_text`, `draw_image`. `canvas(move || draw(...))` redraws when signals it
  reads change. The drawing is an immutable op list the platform replays with Direct2D. There is tile caching for
  pan/zoom (`canvas/tiles.rs`) and damage tracking for animated values (`canvas/damage.rs`). **This is how the grid
  will be drawn (M1).** Risk to measure in M1: every scroll step records a new op list on the engine thread and ships
  it to the UI thread.
- Text width: `measure_text(font: &str, text: &str) -> Points` (CSS font shorthand, platform text engine). Feeds the
  text-measurement cache in `fs-render`.
- Input on any element (`Interactive` trait, `element/builder.rs`): `on_press`, `on_press_down`/`on_press_up`,
  `on_mouse_move`, `on_mouse_enter`/`leave`, `on_wheel` (an element listening takes the wheel from scroll views),
  `on_key_down`/`on_key_up`, `capture_keys`, `on_context_menu`, `on_focus`/`on_blur`, `focusable`, `on_layout`
  (frame size), `on_file_drop`. Global shortcuts: `on_key(keystroke, handler)`, `keymap`.
- Scroll views: `Scrollable` trait (`on_scroll`), virtualized `list` (`element/virtual_list.rs`). The grid will
  probably draw its own scrolling on a canvas instead.
- File dialogs: `pick_paths`, `pick_save_path` (IFileOpenDialog/IFileSaveDialog). Clipboard in `runtime/clipboard.rs`.

## Background work and reporting to the UI

- `spawn(future)`: runs on the engine thread (may hold signals); ends with its owner. **Keep the returned `Spawned`
  alive** (e.g. in `stored(...)`): dropping the handle cancels the task.
- `background(future)` (tokio `spawn`) and `blocking(f)` (tokio `spawn_blocking`): `Send` work on the runtime's
  threads. Pattern for file I/O and long recalculation:
  ```rust
  let task = stored(None::<Spawned<()>>);
  task.replace(Some(spawn(async move {
      let result = blocking(move || load(path)).await;   // worker thread
      status.set(result);                                  // back on the engine thread
  })));
  ```
- `request_animation_frame(f)`, `timer(duration)`, `set_timeout`, `set_interval`.
- `run_on_main_thread(f)` only for APIs that must run on the Win32 UI thread.

## Verified on this machine (2026-12-18, nsh 0.9.0)

- `cargo run -p fs-app` opens the window (Win32 + Direct2D). It compiled on the first try against the APIs above.
- `nsh test nsh.json --trace` (run in `crates/fs-app`) works on our workspace member: it built the crate (7 min 47 s)
  and then its own headless runner in `.nsh/rust/test` (7 min 17 s) the first time, then opened the root headless
  and printed the mount tree: the four text lines, frames, and `perf commit: 2382µs`. The headless window is
  390 × 844 pt (a phone size) unless a test sets one. `.nsh/` is generated and ignored by git.
- `nsh test` builds into `crates/fs-app/target` (about 4 GB), **not** the shared `D:\cargo-target`, so it duplicates
  the normal build. Ignored by git; safe to delete (the next `nsh test` rebuilds it in ~15 min).
- `request_animation_frame` did not fire before the headless run ended (the text still said "measuring…"); in
  the real window it fires and the first-frame time shows.
- Cargo output goes to the machine's shared `D:\cargo-target` (`~/.cargo/config.toml`), not `target\`.
- Logs: dev builds keep a console; `$env:RUST_LOG='info'` shows ours and NSH's. Release-profile builds use the
  GUI subsystem, so they show nothing; use `--startup-bench <file>` for the startup number.
