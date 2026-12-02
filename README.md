# bar-anchor

Open a panel from the waybar icon that was clicked. Waybar doesn't say where
its modules are, so this asks the compositor instead: where the cursor is,
which monitor it's on and which edge the bar sits on. Hyprland knows the
cursor, so the panel opens at the icon; sway and niri know only the monitor,
so the panel opens on that monitor's bar where a `BarHint` from the bar's
config says the icon is. `place` turns the answer into a panel rectangle and
a scale origin, so the open animation grows out of the icon.

It's the shared crate behind the drawers of
[Roundhouse](https://github.com/NathanielInman/roundhouse),
[Tannoy](https://github.com/NathanielInman/tannoy),
[Logbook](https://github.com/NathanielInman/logbook),
[Timetable](https://github.com/NathanielInman/timetable),
[Tablet](https://github.com/NathanielInman/tablet),
[Waybill](https://github.com/NathanielInman/waybill) and
[Layover](https://github.com/NathanielInman/layover). Each one used to keep
its own copy; by November 2026 there were four versions of it.

```toml
[dependencies]
bar-anchor = { git = "https://github.com/NathanielInman/bar-anchor", tag = "v0.3.0" }
```

```rust
// The drawer's layer-shell namespace, a hint for sway and niri, and whether
// to center the panel instead of opening it at the icon.
let anchor = bar_anchor::anchor("tannoy", bar_anchor::BarHint::default(), false);
// The screen's size, the panel's size and the gap to keep from the bar.
let (rect, origin) = bar_anchor::place(anchor.as_ref(), screen_w, screen_h, 420.0, 360.0, 8.0);
```

## One drawer at a time

`drawers` keeps one drawer open across all the apps. Each drawer process
listens on `$XDG_RUNTIME_DIR/bar-anchor/drawers/<name>.sock`, and a drawer
that opens writes `hide` to every other socket there. It doesn't matter
which app the open drawer belongs to or how the new one opened (a lamp, a
key, the command line), and there is no list of apps to keep up to date.

```rust
// At startup, on the board's main loop side:
let _listener = bar_anchor::drawers::listen("tannoy", move || {
    let _ = tx.send_blocking(Msg::OtherDrawerOpened); // then hide() on the UI thread
})?;
// In show(), when the drawer was closed:
bar_anchor::drawers::opened("tannoy");
```

The message is one line, `hide\n`, so an app in another language can take
part in a few lines (Signal Box does, in Go).

## A click outside closes it, and still lands

With the `gtk` feature, `outside` closes the drawer on a press anywhere
outside its panel, on any monitor, without taking that press: click Chrome's
address bar with a drawer open and the drawer closes, the address bar has the
click, and the next key you type goes there.

```rust
// bar-anchor = { ..., features = ["gtk"] }; don't set a keyboard mode yourself.
let outside = bar_anchor::outside::Outside::new(&window, "tannoy"); // the layer namespace
outside.connect(move || drawer.hide());
outside.placed(rect);             // each time the panel is placed
outside.opened();                 // first in show()
outside.closing();                // first in hide()
if !outside.swallow_toggle() {}   // before show() on a toggle: see below
```

The window takes pointer input on its panel only. `press` learns of other
presses from Hyprland: while a drawer is open the mouse buttons are bound to
a non-consuming event, and the binds go when it closes. A press on the bar
icon closes the drawer and then runs the bar's command, which would open it
again; `swallow_toggle` says when a toggle is that same press. Needs
Hyprland's Lua config (0.55 or newer). Elsewhere the window keeps the whole
monitor, the drawer's own handler closes it, and that click is spent.

The `Anchor` JSON is the wire format Switchyard started with, so a panel
process can take it on its command line from the bar's process.

## Changing it

A change lands here, gets a new tag (`v0.1.1`, or `v0.2.0` when an app has
to change with it), and each app moves its `tag` when it wants the change.
`cargo test`, `cargo clippy --all-targets -- -D warnings` and
`cargo fmt --check` all pass before a tag.

## License

MIT
