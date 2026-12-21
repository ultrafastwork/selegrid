# NSH notes

What we learned about NSH (Native Shell) by reading the installed CLI and the crate sources. Never write NSH APIs
from memory: check here, `nsh --help`, and the sources in `~/.cargo/registry/src/*/nsh-core-<version>` (and
`nsh-base-<version>`, `nsh-platform-windows-<version>`; `<version>` is the pin in `crates/sg-app/Cargo.toml`,
**0.10.1** now). Online docs: <https://nsh.dev>, model-readable at <https://nsh.dev/llms.txt>.

## Version

- **Policy (owner, M1): use the latest NSH.** Current: CLI **nsh 0.10.1** (scoop,
  `C:\Users\<you>\scoop\apps\nsh\current`) and the `nsh-*` crates pinned `=0.10.1`.
- The CLI's generated README says to keep the `nsh-*` crates at the CLI's version, because `nsh run`/`nsh test`
  build their runners from the same version. So the pins are exact and move together with the CLI.
- At the start of each milestone, check for a newer release: `scoop status` (or `scoop info nsh`) and
  `cargo search nsh-core --limit 1`. If there is one (the owner asked for the latest, so this is pre-approved):
  1. `scoop update nsh`, then `nsh --version`.
  2. Set every `nsh-*` pin in `crates/sg-app/Cargo.toml` to that exact version (`=x.y.z`) and `cargo build -p sg-app`.
  3. Compare the public items of the files the APIs below come from (`element/host.rs`, `element/builder.rs`,
     `ops.rs`, `element/ambient.rs`, and `nsh-platform-windows`'s `app.rs`, `fps.rs`, `canvas.rs`) between the old
     and new sources, fix what broke, and note changes in "Upgrades" below.
  4. Delete `crates/sg-app/.nsh/rust` (generated runners for the old version; `nsh test` regenerates them).
  5. Update the version numbers here and in `README.md`, then run `./scripts/check.ps1` and commit.
- The scoop install has no local docs besides `README.md`; the crate sources are the reference (well commented).

## Upgrades

- **0.9.0 → 0.10.1 (2026-12-19, start of M1).** Built without code changes. The APIs listed below are unchanged;
  additions we may use: `on_drag_enter`/`on_drag_over`/`on_drag_leave`/`on_drop` (drag and drop, M9 images),
  `on_aux_click` (middle click), `pass_secondary_press`, and the Windows app's `set_ui_scale` (zoom, M11).
  Removed: `stays_open_on_press_outside` (unused). The `nsh::fps` line format is the same.

## What NSH is

- A cross-platform native UI framework: TSX on QuickJS, or **pure Rust** with no JS VM. We use the pure Rust mode
  (`nsh init --template rust`). Reactive model after Solid: `signal`, `memo`, effects, owners.
- Windows backend: Win32 windows, Direct2D drawing, DirectWrite text (`nsh-platform-windows`).
- Threads: `run_app` starts a UI thread (`nsh-ui`) for Win32; components, signals and handlers run on NSH's
  **engine thread**; the core sends "mount batches" to the UI thread. So our Rust UI code is already off the
  Win32 message loop, but long work in a handler still stalls the app's updates.

## Project layout and commands

- `crates/sg-app` is a Rust NSH app: `nsh.json` (`"rust": "."`, `"root": "App"`), `src/lib.rs` (root component
  `App`, registered with `#[native_module("sg-app/native")]`), `src/main.rs` (`nsh_platform_windows::run_app`).
- Run the app: `cargo run -p sg-app` (dev build; console shows logs with `$env:RUST_LOG='info'`).
  Release-profile builds use the Windows GUI subsystem (no console).
- `nsh run crates/sg-app`: dev host with rebuild-and-restart on Rust changes. Not tried yet (it builds another
  runner, ~7 min the first time); `cargo run -p sg-app` is the command we use.
- `nsh test`: runs `cargo test` of the crates, then `*.test.tsx` files headless (the Rust root is opened with
  `open(".")` from `nsh/test`; `app.texts()`, `app.press("Label")`). `nsh test nsh.json --trace` shows what the root
  mounts and each commit's time. We use plain `cargo test` for logic; headless NSH tests are for UI wiring.
- `AppOptions { trace, fps, .. }`: `fps: true` logs frame rate, frame phases, commits, CPU and memory once a second
  (log target `nsh::fps`). Use this for the M1 scrolling measurement.

## APIs we will need (from the sources; checked against 0.9.0 and 0.10.1)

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
  text-measurement cache in `sg-render`.
- Input on any element (`Interactive` trait, `element/builder.rs`): `on_press`, `on_press_down`/`on_press_up`,
  `on_mouse_move`, `on_mouse_enter`/`leave`, `on_wheel` (an element listening takes the wheel from scroll views),
  `on_key_down`/`on_key_up`, `capture_keys`, `on_context_menu`, `on_focus`/`on_blur`, `focusable`, `on_layout`
  (frame size), `on_file_drop`. Global shortcuts: `on_key(keystroke, handler)`, `keymap`.
- Scroll views: `Scrollable` trait (`on_scroll`), virtualized `list` (`element/virtual_list.rs`). The grid will
  probably draw its own scrolling on a canvas instead.
- File dialogs: `pick_paths`, `pick_save_path` (IFileOpenDialog/IFileSaveDialog). Clipboard in `runtime/clipboard.rs`.

## Learned while building the grid (M1, 0.10.1)

- **Canvas cost:** recording a full 1200 × 800 grid (≈430–720 ops) takes 0.7–3 ms on the engine thread in
  dev-release, and Direct2D replays it within the frame: 60 fps while scrolling 1M filled rows (numbers in
  `progress.md`). At 1918 × 1120 with every text new each frame, D2D paint reached 9–13 ms and frames dropped to
  50–59 fps. DirectWrite layouts are cached per canvas by text, so scrolling reuses them; jumps don't.
- **Each `clip` is a Direct2D layer** (expensive): clip per pane or per overflowing text, never per cell.
- Text: `measure_text(font, text) -> Points` works from handlers and painters; `text_baseline(Bottom)` puts the
  em-box bottom at y. `CELL_FONT = "14.6667px Calibri"` (11 pt at 96 dpi).
- Keys: `.focusable(true)` + `.element_ref(&r)` and `r.focus()` (call it in the first `request_animation_frame` and
  on press) give the canvas the keys. `KeyEvent.key` uses DOM names (`"ArrowUp"`, `"PageDown"`, `" "`); use
  `KeyEvent.code` (`"KeyA"`) for Ctrl+letter shortcuts. `capture_keys(KeyCapture::keys(..))` with
  `nsh_core::keymap::Keystroke::parse_with("ctrl+shift+home", false)` stops native defaults for those keys only;
  we don't use `KeyCapture::All`, so Alt+F4 and Alt menus keep working.
- Pointer: `on_press_down`/`on_press_up` (`PressEvent { position, modifiers, clicks }`, `clicks == 2` for a double
  click; press-up arrives even outside the element), `on_mouse_move` (`MouseEvent.pressed_button` is `Some` while
  dragging; at most once per frame), `on_mouse_leave` (last position). Whether moves keep coming once the pointer
  leaves the window during a drag is **not verified**; the grid treats a leave during a drag as "past the nearest
  edge" and auto-scrolls from a `request_animation_frame` chain (keep the `Spawned` in a `Stored`).
- `.cursor(move || signal.get())` sets the pointer shape (`Cursor::ColResize`, `Cursor::RowResize`).
- Styles: Tailwind-named helpers come from a macro (`px_2`, `py_1`, `gap_2`, `text_sm`, `rounded(px(4.0))`,
  `hover(|s| s.bg(..))`, `border_b(px(1.0))`), so grep `nsh_macros::style_helpers!` in `element/style.rs` for
  names. Theme colors are shadcn tokens on `nsh_base::theme()` (`background`, `foreground`, `muted`, `accent`,
  `border`, …).
- Bench logs: `env_logger` writing to a file (`--scroll-bench <out>` writes `<out>.fps.log`) captures `nsh::fps`.

## Learned while building editing (M2, 0.10.1)

- Text box: `nsh_core::element::input()` (not in the prelude). `.value(closure)` is controlled: the core sends the
  value only when it differs from the box's current text, so returning what the user just typed costs nothing.
  But any other text overwrites what is being typed: keep typed text in a signal until submit (our name box).
  `.on_change(&str)`, `.on_submit(&str)`, `.on_selection_change(&Selection { start, end })`, `.multiline(true)`,
  `.scrollbar(nsh_core::ScrollbarSetting::Hidden)`, `.auto_correct(false)`, `.select_text_on_focus(true)`.
  Positions are **UTF-16 units**; we convert at the boundary (`editing::utf16_of` / `chars_of`).
- Selecting from code: `ElementRef::set_selection(start, end)`. Commands go out after the commit's mount items,
  so a selection sent with a new value lands on the new text. `.selected_range(..)` applies only when its value
  changes (and when the box is made), so it can't put the caret back to the same place twice; we use
  `set_selection`.
- Focus: `ElementRef::focus()`; `ElementRef::on_focus_in(..)` / `on_focus_out(..)` (call while an owner lives).
- Keys while a text box has the focus: `on_key_with(keystroke, KeyOptions { when: When::Always, over_focused:
  OverFocused::Always, repeat: true, ..Default::default() }, handler)`. Bindings live as long as the owner that made
  them: we make the editing keys inside `when(editing, ..)` (and the arrows inside a nested `when`), so they exist
  only while a cell is edited. `on_key_with` **panics** on an unparsable or reserved keystroke (Alt+F4, Ctrl+Q, F11).
- Typing on a canvas: `on_key_char(KeyOptions::default(), |text| ..)` gets typed characters while no text box has
  the focus — not a lone Space and not Ctrl/Alt combinations, so Space comes from the canvas's `on_key_down`.
- Dialogs (since M12 our own `message.rs` stands in for all of them, see "M12"): `nsh_base::alert_dialog().title(..).description(..).action("ok", "OK").close_on_escape(true).show()`
  is a future (`Result<AlertDialogResult, String>`); await it in `spawn`.
- Tasks: dropping a `Spawned` cancels it, including from inside itself. A task that replaces its own handle
  cancels itself; we run follow-ups in a loop inside one task (recalculations, dialogs).
- Worker: `blocking(f).await` gives `Result<R, JoinError>`; `R` must be `Send` (our `RecalcJob` owns the engine).
  `set_timeout(duration, f) -> Spawned<()>`.

## Learned from the on-screen check (2026-12-19, 0.10.1)

- **Tasks belong to the owner they start under.** `spawn`, `set_timeout` and `request_animation_frame` made inside
  a key binding's handler belong to that binding's owner: when the binding goes (our editing keys live inside
  `when(editing, ..)`), the task is cancelled. Enter started the recalculation from the Enter binding, the edit
  ended, the task died and the grid stayed "calculating" forever. Keep `Owner::current()` from where the component
  is made and start long-lived tasks with `owner.run(|| spawn(..))` (`Grid::owner`).
- **A press is a tap, not a drag.** Once the pointer moves more than `PRESS_SLOP` (10 pt) from where it went down,
  NSH cancels the press: `on_press_up` fires *with the button still down* and no `on_press_up` comes at the real
  release. For a drag, listen to `on_pan_start` / `on_pan_end` (that makes the element a pan candidate; a pan starts
  after `PAN_SLOP`, 6 pt, before the press is cancelled). `on_pan_end` comes when the button goes up anywhere, even
  outside the window; `PanEvent` has `origin` (window points, where it went down) and `translation`. Mouse moves
  keep coming to `on_mouse_move` during a pan. Our canvas ends a drag at `on_press_up` only if no pan started.
  (`on_mouse_up` also exists, but fires only over the element.)
- **Window title**: set it on the window element (`app_window().title(..)`); `AppOptions::title` alone left the
  title bar and taskbar entry empty.
- **Canvas text with a line break draws nothing**: `fill_text` with `\n` in it shows no text. We strip breaks
  before drawing (Excel's look with Wrap Text off).
- A `multiline(true)` input grows with its lines unless it has a fixed height; the formula bar is `.h(px(22.0))`.
- Computer-use testing: the grid canvas takes only real input (the tool's background clicks are refused), so the
  check needs full-screen control. The tool types non-ASCII and long strings through the clipboard (Ctrl+V), which
  the grid doesn't handle until paste exists.

## Learned while building files (M3, 0.10.1; none of it seen on screen yet)

- **File dialogs**: `pick_paths(OpenDialog::files().filter(FileFilter::new("Excel Workbook", ["xlsx"])))` and
  `pick_save_path(SaveDialog::new().file_name("Book1.xlsx").filter(..).directory(..))` (`nsh_core::file_dialog`) are
  futures: `Result<Option<..>, String>`, `None` when cancelled. The first filter is preselected. The save dialog
  doesn't promise to add an extension: we add `.xlsx` when the name has none we know.
- **Asking before the window closes**: `WindowAttributes` (`nsh_core::desktop`, `Default` with `Option` fields;
  set `close_on_press = Some(false)`) on `app_window().attributes(..)`, plus `.on_close_press(|reason| ..)`; the
  close button and Alt+F4 then only report, and the app calls `quit()` when ready.
- **Window title** follows a closure: `app_window().title(move || grid.read(|m| m.title()))`.
- **Menus**: `nsh_core::element::desktop::popup_menu(vec![MenuItem::new("Save\tCtrl+S").on_select(..),
  MenuItem::separator(), ..])` shows a native menu at the pointer when called (the returned answer need not be
  awaited). `MenuItem::shortcut` panics on a bad keystroke and may bind it; we write the shortcut after a tab in
  the label and bind keys with `on_key_with` instead. `subtitle` shows on macOS only.
- **Dialogs with choices**: `alert_dialog().action("save", "Save").destructive("discard", "Don't Save")
  .cancel("cancel", "Cancel").show().await` → `AlertDialogResult { action: Option<SharedString>, .. }`.
- **Dropped files**: `.on_file_drop(|e: &FileDropEvent| ..)`; `e.uris` are `file:///C:/a%20b.xlsx` URLs
  (`files::path_of_file_url`).
- **App-wide shortcuts**: `on_key_with("ctrl+s", KeyOptions { when: When::Always, over_focused:
  OverFocused::Always, .. })` works while a text box has the focus too.
- **`Stored<T>`** has `with(|v: &mut T| ..)` and `replace`, no `update` (that's `Signal`'s).
- **Timers in a task**: `timer(duration).await` (a `Delay`); a polling loop of these waits on model state (our
  Save flows wait for `SaveState::Done`). `blocking(f)` returns a tokio `JoinHandle` (`Result<R, JoinError>`).

## Learned while building formatting (M4, 0.10.1; seen on screen 2026-12-19)

- **Canvas**: `Painter` has `save`/`restore`, `translate(x, y)`, `rotate(Radians(f32))` (clockwise, as Canvas 2D),
  `scale`, `line_width`, `line_dash(&[Points])` (`&[]` turns dashes off again: the dash stays set otherwise),
  `stroke_style`, `begin_path`/`move_to`/`line_to`/`stroke`. `font(&str)` takes CSS shorthand parsed by
  `CanvasFont::parse`: `italic`/`bold`/numeric weights, then the size (`14.6667px`, `11pt`), then the family
  (spaces allowed: `bold 20px Times New Roman`).
- **Menus**: `MenuItem::submenu(label, items)` nests; `.checked(bool)` ticks an item; `.disabled(bool)`. Our
  ribbon's drop-downs are native popup menus (`popup_menu_at`); its answer is a future we drop.
- **Text prompt — not on Windows**: `alert_dialog().input(AlertDialogInput::..)` compiles and resolves, but
  the Windows backend (`nsh-platform-windows` `system.rs` `show_dialog`) draws only the title, message and
  buttons: no text field (seen on screen, 0.10.1). Our number format prompt is a strip of our own under the
  ribbon instead (`ribbon/view.rs` `prompt_strip`: `input().auto_focus(true).select_text_on_focus(true)`,
  `on_submit` for Enter, an `escape` key binding to cancel). Check again after an NSH upgrade.
- **`.cancel(id, label)`** adds the cancel-role button of an alert dialog.
- **The in-cell text box can be late**: typing queued during a recalculation is replayed and opens the editor,
  but the text box takes the keyboard before it has the model's text, then reports its own (shorter) text
  through `on_change`. `editing.rs` (`box_behind`, `box_seen`) puts the characters it typed back on top of
  the model's text.
- **Toolbar text styles**: `font_weight(FontWeight::BOLD)`, `italic()`, `underline()`, `line_through()`;
  `flex_wrap()` lets a row wrap onto more lines.
- **Press counts**: `on_press_down(|e: &PressEvent| e.clicks)` is 2 on a double click (the format painter's
  "keep painting").
- **A canvas clip is expensive**: `Painter::clip` builds a geometry and pushes a Direct2D *layer* with an
  anti-aliased mask (`nsh-platform-windows` `canvas.rs`, `push_mask`); there is no axis-aligned clip on the
  canvas. A frame of a big window with one clip per cut-off text (~150) ran at 50 fps; sharing one clip per column
  (`scene.rs`, `cut`) brought it to 60. Keep clips per frame in the single digits.

## Learned while building the clipboard and fill (M5, 0.10.1; not seen on screen yet)

- **Clipboard**: `set_clipboard_item(ClipboardItem { text, html })` and `clipboard_text()` only: no custom formats
  (Excel's `XML Spreadsheet`), no reading HTML, no sequence number. We use the `clipboard-win` crate on worker
  threads instead (`sg-app/src/system_clipboard.rs`); opening the clipboard with no owner window works from any
  thread (checked against Excel with `examples/clipboard_live.rs`).
- **Animated canvas arguments**: `Painter::line_dash_offset(impl Into<CanvasArg>)` takes `&AnimatedValue`
  (`CanvasArg: From<&A: Animated>`), so a value animated with
  `value.keyframes([Keyframe::new(0.0), Keyframe::new(-8.0)], KeyframeTiming::new(500.0).easing(Easing::Linear)
  .infinite().frame_rate(20.0))` moves dashes without our canvas closure running again (the marching ants).
  `animated_value(f32)` needs an owner (`Owner::run`); `value.stop()` ends it. Dropping the `AnimationEnd` the
  call returns doesn't stop it.
- **Cursors**: `Cursor::Crosshair` for the fill handle (Excel's thin black cross isn't among NSH's cursors).
- **Ctrl+Alt+V** arrives as `on_key_down` with `modifiers.ctrl && modifiers.alt` and `code == "KeyV"` (AltGr is
  Ctrl+Alt on Windows, so a layout's AltGr+V lands there too).

## Learned while building sheets and structure (M6, 0.10.1; seen on screen 2026-12-19)

- **An open popup menu loses its keys to a canvas's `capture_keys`.** NSH's `WH_GETMESSAGE` hook (window.rs,
  `suppress_translation`) also runs inside `TrackPopupMenuEx`'s own message loop: a key the focused view captures
  (our grid captures Escape, arrows, Enter) is rewritten to NSH's private key message, the menu never sees it, and the
  menu then stops answering the mouse too: the app looks frozen with the menu open. Workaround: every menu opens
  through `Grid::show_menu`, which sets the canvas's `capture_keys` (it takes a closure) to `KeyCapture::None` until
  `popup_menu`'s `Answer` resolves (it does once the menu closes, chosen or dismissed). Worth reporting upstream.
  `GetGUIThreadInfo` flags `0x14` (menu mode, popup) tell a stuck menu from a hung app; `WM_CANCELMODE` to the owner
  closes it.
- Lists: `each(items, key, |item: ReadSignal<T>, index: ReadSignal<usize>| view)`; keys must change when an item
  should be rebuilt (we key tabs by index and name). `computed(f)` gives a `Memo<T>` that notifies only on change.
- Right click: `on_context_menu(|e: &ContextMenuEvent| ..)`, position in the view's coordinates; `popup_menu(items)`
  opens at the pointer. `MenuItem::submenu(label, items)`, `.disabled(true)`, `MenuItem::separator()`.
- Drags: `on_pan_start` / `on_pan_end(PanEvent { cancelled, origin, translation, .. })`; frames from
  `on_layout(|b: &Bounds<Points>| ..)`.
- Dialogs: `alert_dialog()...destructive(id, label).cancel(id, label)` draws a red button; start a fresh
  `alert_dialog()` for it, or an earlier `.action("ok", "OK")` stays as a third button.
- Theme colors are `AdaptiveColor` (`AdaptiveColor::rgb(light, dark)`), not `Hsla`; `font_weight` takes a value,
  not a closure.
## Learned while building the ribbon (M7, 0.10.1; seen on screen 2026-12-20)

- **A lone Alt isn't reported**, and Windows answers it with `WM_SYSCOMMAND`/`SC_KEYMENU` (the next key then beeps).
  `alt_key.rs` subclasses the window and swallows it, leaving Alt+Space.
- **Menu letters**: NSH writes every `&` of an item's label as `&&` (not in `MenuItem::submenu` labels), so labels can't
  have access keys. We put a private character before the letter and turn it into `&` on `WM_INITMENUPOPUP`. Drop this
  when NSH supports access keys.
- **`select_text_on_focus` doesn't select** in a text box that appears because a menu item was picked: the text stays
  and typing is added to it. `grid::open_selected` focuses and calls `set_selection` on the next animation frame.
- **Icons**: `svg(ImageSrc::svg_markup(..))` is sharp at any scale, `currentColor` follows the text color, the source may
  be reactive. `MenuItem::icon` draws an SVG in the menu's text color, so color swatches are `ImageSrc::rgba` pixels.
- **No z-index**: siblings paint in order. `flex_col_reverse` keeps the look and paints the tab row last, so its key tips
  lie over the buttons. `overlay()` has `on_press_outside` and `on_cancel`.
- **Menus**: `popup_menu_at(items, Point)`; the owner it was made in must live as long as the menu (`create_root`),
  disposing it closes the menu.
- **Title bar**: `TitleBarOptions { style: Hidden, height }` on the window plus `nsh_base::title_bar()` gives our own bar;
  Windows keeps drawing its buttons, and dragging and maximizing work.
- `.label(..)` names an icon button for screen readers. `.truncate()` needs `.flex_shrink(1.0)` in a row.
  `set_color_scheme(Appearance::Light)` overrides Windows' setting.

## Learned while building the data tools (M8, 0.10.1; seen on screen 2026-12-20)

- **`modal()`** works as a window of ours: it covers the app, keeps Tab inside and reports Escape (`on_cancel`). **`overlay()`**
  with `.anchor(..)` and a virtualized **`list(..)`** inside it works for the filter's list.
- **Focus goes to whoever asks last in a commit.** An input's `auto_focus` counts as it mounts, so a `focus()` on the canvas
  in the same step (closing a list, then opening a window) wins and typing goes to the grid. `open_selected` (dialogs' text
  boxes) asks on the next frame; `Grid::refocus` does nothing while a window of ours is open.
- **Enter belongs to the focused button**, even over an `OverFocused::Always` binding: a clicked dropdown took it and
  reopened. `bind_ok` uses `OverFocused::Pointer`: Enter is OK after a click, and presses a control Tab reached.
- **A key press on a button has no place** (`PressEvent::clicks == 0`, position 0,0): measure the element first
  (`Grid::show_menu_by`).
- **The Escape that closes a native menu can also reach the window behind it**: `Grid::menu_took_key`.
- **`alert_dialog`**: the last `.action(..)` is the default button (Enter), whatever comes first on screen. With a `.cancel(..)`
  button, Escape presses it without `close_on_escape`; setting that one also lets a click outside cancel (they are one switch).
- **A window opened by a key hears that same key.** What a key opens or sends goes out in the next frame
  (`close_dialog_then`, `close_list_then`).
- **A binding can't tell a text box of several lines from one of one line.** `Grid::in_message` lifts the Enter binding while such a
  box has the keyboard (`on_focus_in` / `on_focus_out` of its ref; an `effect` owns what it binds and drops it when it reruns).
- **`Percentage` is a fraction**: `Percentage(0.5)` is 50%, also for `scroll_to_index`'s position.
- **A `stored` value goes with its owner**: read it before closing the window that made it. The memo is called `computed`.

## Learned while building pictures (M9, 0.10.1; seen on screen 2026-12-20)

- **The canvas draws images by URI only**: there is no call that takes pixels. Its `loader` fetches them through a
  `Transport`, and ours (`shelf.rs`) answers addresses of our own, so nothing touches the network. Only the first
  `set_transport` counts: call it before any image is drawn.
- The loader reads on 6 threads, 4 per host, and remembers a failure for 30 s. `load_bitmap` runs to its end once started.
  `prefetch_image` only reads the bytes. A picture that isn't there yet simply isn't drawn, and nothing says when it is: we ask
  for another frame ourselves.
- The canvas holds on to the frames it draws, besides the image budget (`nsh_core::image::budget().set_limit`).
- **`measure_text` rounds up to a whole point** (`width.ceil()` in the Windows text engine). Adding up single characters counts
  a 7.41 px digit as 8: measure a run of 16 and divide.
- `ElementRef::measure()` is a future giving `Option<Measurement { frame, page }>`. `MouseEvent` has `modifiers`, `PanEvent` has
  none. Dropped files: `FileDropEvent.page_position`.
- `svg::rasterize` gives premultiplied pixels.
- **`nsh test <file>.test.ts --target windows --headless`** drives the app in its real window, off the screen (first build
  about 14 minutes into `crates/sg-app/target`, then seconds). `app.keyboard.down("ctrl")` holds a key during `app.drag`; its
  docs say not on Windows, but it works. `drag` and `dropFiles` act on the middle of a view (`.test_id("grid")`), so the window's
  size decides where. `keyboard.press` doesn't reach a window in the background: press a button instead. `texts()` leaves
  inputs out: `value("id:name-box")`. Give the test file itself, not its folder. `nsh init` in an empty folder writes the API's
  declarations (`.nsh/types/nsh/test.d.ts`).## Background work and reporting to the UI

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

## Learned while building charts (M10, 0.10.1; seen on screen 2026-12-20)

- `Painter::render(size, options)` draws a painter to a PNG without a window (`bench.rs`, `chart_images`): the way to look at what
  we draw without a screenshot. Set `options.scale = Some(1.0)` for one pixel per point.
- A canvas font is a CSS font: `11px Aptos Narrow, Calibri` falls back to the next family when the first isn't installed. Name a
  fallback always (`Face::css` in `looks.rs`).
- Measured text widths come in whole points. Measure at 8 times the size and divide (`charts/mod.rs`, `FINER`).
- `Painter::arc` takes `Radians`; the other way round is `arc_counterclockwise`. `line_dash(&[])` ends a dashed line, and line caps and
  joins stay set until changed back.
- Alt with a function key reaches the canvas's `on_key_down` as any other key (Alt+F1).

## Learned while polishing (M11, 0.10.1)

- **Shutdown and installers skip the close button.** `WM_QUERYENDSESSION` goes to NSH's hidden main window, and by default the
  app just ends. `set_quit_request_options(QuitRequestOptions::default().system(true))` with an `on_quit_request` listener
  holds a shutdown so the app can ask; answer with `quit()` or `cancel_quit_request()` (110 s at most). We switch it on only
  while there are unsaved changes. An installer's request (Restart Manager) and a forced end are never held.
- `on_app_quit` runs on those ends too. Its future gets 200 ms, but what the closure does before returning it is waited for,
  so the recovery copy is written there.
- NSH's windows take the program's icon from resource number 1 (`build.rs`, `set_icon_with_id(.., "1")`).
- **`WheelDelta::Lines` is in lines, not notches** (its doc says "notches"): a notch arrives as Windows' lines-per-notch setting,
  3 by default. Until M11 we multiplied by 3 again, so a notch scrolled 9 rows.
- A UI test in the real window (`--target windows`) can't turn the wheel ("headless only for now"), and the computer-use tool's
  scroll can't hold a key: check Ctrl+wheel with real input sent while our test window is in front.
- **Updater** (used since M14, `updates.rs`): `nsh-updater` has the parts without network or UI (config, signed manifest,
  checked download, install); `nsh-core`'s `runtime::prompt_for_update` runs them for a Rust app. What it takes:
  - Features `updater` and `net` of `nsh-platform-windows` (off with `default-features = false`). Without `net` the
    engine has no network and NSH never makes an updater host: nothing checks, with no error.
  - `AppOptions::asset_base` naming a folder with `nsh-updater.json` (what `nsh package` writes: `id`, `version`, `name`,
    `github` or `url`, `publicKey`); NSH reads it as `asset:/nsh-updater.json`. Without it, no updates (a dev run).
  - `Installation::current` finds the app only if beside the program are `nsh\app.json` with the same `id` and
    `nsh\assets\nsh-updater.json` with the very bytes read. Else `canInstall` is false.
  - The archive (`<name>-<version>-windows-x86_64.zip`) holds one folder; its entries replace the app folder's one by one
    (Windows can't rename the folder of a running program). What is in use is renamed `.nsh-updater-old-<pid>-<name>` and
    removed at the next check. Inno Setup's `unins000.*` stay.
  - Patches (`update-manifest --previous`, zstd against the old files) fit only a folder that is exactly the previous
    zip: `delta::base` hashes every file in it, Inno Setup's `unins000.*` included, though the swap leaves those alone
    (NSH 0.10.1; its own `nsh package` installer has the same problem). So our installer puts the uninstaller elsewhere
    (`UninstallFilesDir`). Measured: a small code change makes a 1.5 MB patch for a 17 MB zip, one string of the same
    length 6 KB; making it takes 8 s. Only from the version just before; a mismatch falls back to the zip.
    `nsh_updater::delta::base`/`apply` are public, so a folder can be checked against a manifest's `base` by hand.
  - `set_update_presenter(|prompt| ..)` replaces NSH's prompt window; `UpdatePrompt` has `download`,
    `install_on_quit`, `install_and_restart`. With `quiet(true)` NSH shows nothing itself (no "up to date" or error box,
    which would be Windows' message boxes) and `prompt_for_update` says nothing of how the check went: we keep the
    manifest our transport (`set_updater_transport`) read and check it again with `nsh_updater::Config::check`.
  - NSH keeps "skip" and "automatic" in `<data dir>\updates\prompt.json`; NSH's automatic installs without calling the
    presenter, so we keep ours (`updates.txt`) and never set NSH's.
  - `install_and_restart` quits as `quit()` does (no quit request), then starts the program again with its arguments.

## Verified on this machine (2026-12-18, nsh 0.9.0)

- `cargo run -p sg-app` opens the window (Win32 + Direct2D). It compiled on the first try against the APIs above.
- `nsh test nsh.json --trace` (run in `crates/sg-app`) works on our workspace member: it built the crate (7 min 47 s)
  and then its own headless runner in `.nsh/rust/test` (7 min 17 s) the first time, then opened the root headless
  and printed the mount tree: the four text lines, frames, and `perf commit: 2382µs`. The headless window is
  390 × 844 pt (a phone size) unless a test sets one. `.nsh/` is generated and ignored by git.
- `nsh test` builds into `crates/sg-app/target` (about 4 GB), **not** the shared `D:\cargo-target`, so it duplicates
  the normal build. Ignored by git; safe to delete (the next `nsh test` rebuilds it in ~15 min).
- `request_animation_frame` did not fire before the headless run ended (the text still said "measuring…"); in
  the real window it fires and the first-frame time shows.
- Cargo output goes to the machine's shared `D:\cargo-target` (`~/.cargo/config.toml`), not `target\`.
- Logs: dev builds keep a console; `$env:RUST_LOG='info'` shows ours and NSH's. Release-profile builds use the
  GUI subsystem, so they show nothing; use `--startup-bench <file>` for the startup number.

## Learned while changing the look (M12, 0.10.1; seen on screen 2026-12-20)

- **Colors**: `Root::of::<App>().tokens(..)` sets the design tokens before the first frame; `AdaptiveColor` pairs then follow
  Windows' mode by themselves, in an open window too.
- **`alert_dialog` always has Windows' own colors and accent**, so message boxes are ours (`message.rs`, a `modal()`).
- **Menus can't be colored through NSH.** Windows paints a background brush (`SetMenuInfo`) under the items only, which looks
  two-toned, so we draw the items (`menu_paint.rs`): `MFT_OWNERDRAW` at `WM_INITMENUPOPUP`, then `WM_MEASUREITEM` and `WM_DRAWITEM`.
  NSH sets an item's bitmap (our color swatches) after the menu opened: we take it over at `WM_ENTERIDLE` and clear it, as an item
  with a bitmap keeps Windows' size. The edge is redrawn there too.
- **A menu that fades in gets no `WM_NCPAINT` or `WM_PAINT`** (seen 2026-12-21): Windows sends it `WM_PRINT` once (frame,
  then `WM_PRINTCLIENT`), fades that picture in and keeps showing it, so the frame `WM_ENTERIDLE` draws during the fade is
  lost and Windows' bright edge stayed until the next idle after it (a mouse move; a screenshot key hid it too, so pictures
  never caught it). A thread `WH_CBT` hook subclasses each `#32768` window as it is made and draws our edge after its
  `WM_PRINT` (and `WM_NCPAINT`). To check without eyes: `PrintWindow` on the open menu's window and read its edge pixels.
- **A menu opened while our window isn't in front gets none of these messages**: it shows in Windows' colors with our letter
  marks as small signs (M11 did the same). Clicks and keys always bring the window to the front first, so only a program driving
  the app from behind sees it.
- **The grid loses the keyboard after a ribbon menu closes with Escape** unless it is given back before the menu opens
  (`Ribbon::show`).
- **`.focus(..)`** styles an element whenever it has the keyboard, **`.focus_visible(..)`** only once a key put it there. NSH draws
  no focus mark of its own on a pressable view.
- **`modal()` slides in**: a picture taken at once shows it halfway.
- **Opening where the user left it**: `window().restore_bounds(true)` keeps the placement (mode and normal bounds) in NSH's
  storage under `nsh.window:<id>` whenever the platform reports a change, not only on close, and fits it onto the displays at the
  next open; a kept placement wins over `default_mode` / `default_position`, which only shape the first launch. **Without
  `AppOptions::data_dir` that storage is `%APPDATA%\default\storage.json`** (the run_app Rust root has no id of its own), shared
  with any app that also leaves it unset: set it (we use `%APPDATA%\Selegrid`).
- **Checking without the mouse**: a script can press buttons through UI Automation (`InvokePattern`), post `WM_SYSCOMMAND` /
  `SC_KEYMENU` and `WM_KEYDOWN` for key tips, and take pictures with `PrintWindow`, also behind other windows. Menus need the window
  in front, so one window at a time. Popups (the filter's list) are windows of their own. The ribbon's tabs have no press action
  for UI Automation.

## Learned while renaming the app (FastSpreadsheet to Selegrid, 2026-12-21, 0.10.1)
- **What NSH keeps under the app id** (`AppOptions::app_id`, read in `nsh-platform-windows` and `nsh-engine`), and whether we
  use it: the process's AppUserModelID (taskbar grouping; set on every start, nothing stored); the mutex
  `Local\nsh-app-<id>` (single instance; gone with the process); `HKCU\Software\Classes\AppUserModelId\<id>` (toasts; written
  only when the app first asks about notifications: we never do, and this machine has none); `HKCU\Software\Classes\<id>.<n>`
  and `Directory\shell\<id>` (nsh.json `fileTypes`: we register file types in the installer instead, none here); a value named
  `<id>` in the `Run` key (login item: off); `%LOCALAPPDATA%\<id>\WebView2` (web views: none) and the image cache under
  `%LOCALAPPDATA%\<id>` (images it downloads: none; this machine has no such folder). **Everything NSH stores for us is in
  `AppOptions::data_dir`**: `storage.json` (the window's place) and, if it logs to files, `logs`. So moving our
  `%APPDATA%` folder (`sg-io`'s `folders.rs`) moves NSH's too; the old id left nothing to clean up.
- `%APPDATA%\default` on this machine is NSH's storage from before we set `data_dir` (M12): not ours to move or delete.
