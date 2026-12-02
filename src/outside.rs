//! A click outside the panel closes the drawer and lands where it was aimed.
//!
//! A drawer's window covers its monitor so the panel can animate anywhere on
//! it, and holds the keyboard while open, so keys work without a click. Left
//! at that it is a modal: it eats the click that closes it and keeps the
//! keyboard from every other window. [`Outside`] narrows it to the panel:
//!
//! - the window takes pointer input on the panel only, so a click anywhere
//!   else goes to whatever is there;
//! - [`press`](crate::press) reports that click and the drawer closes;
//! - closing gives up the keyboard and the pointer at once, before the close
//!   animation, so the clicked window has both right away.
//!
//! Where the compositor can't report presses (sway, niri) the window keeps
//! the monitor and the drawer's own outside-click handler closes it: that
//! click is spent, but the keyboard is on demand, so a click on another
//! monitor takes it.

use crate::press::{Press, Presses, watch};
use crate::{Rect, hypr};
use gtk::prelude::*;
use gtk::{cairo, glib};
use gtk4_layer_shell::{KeyboardMode, LayerShell};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

/// How soon after an outside press on the bar a toggle is that same press.
const SAME_CLICK: Duration = Duration::from_millis(600);

enum Msg {
    /// Presses are being reported (or can't be) for this opening.
    Watching(Option<Presses>),
    /// A press, and the layer surfaces at that moment (`None` when Hyprland
    /// did not say).
    Press(Press, Option<Vec<(String, hypr::Layer)>>),
}

pub struct Outside {
    window: gtk::Window,
    name: String,
    on_outside: RefCell<Option<Box<dyn Fn()>>>,
    rect: Cell<Rect>,
    open: Cell<bool>,
    /// Counts openings, so a late message from an earlier one is ignored.
    opening: Cell<u64>,
    presses: RefCell<Option<Presses>>,
    bar_press: Cell<Option<Instant>>,
}

impl Outside {
    /// For `window`, whose layer-shell namespace is `name`. Then call
    /// [`connect`](Self::connect).
    pub fn new(window: &impl IsA<gtk::Window>, name: &str) -> Rc<Outside> {
        let o = Rc::new(Outside {
            window: window.clone().upcast(),
            name: name.to_owned(),
            on_outside: RefCell::new(None),
            rect: Cell::default(),
            open: Cell::new(false),
            opening: Cell::new(0),
            presses: RefCell::new(None),
            bar_press: Cell::new(None),
        });
        let w = Rc::downgrade(&o);
        o.window.connect_map(move |_| {
            if let Some(o) = w.upgrade() {
                o.apply_region();
            }
        });
        o
    }

    /// What a press outside the panel does: close the drawer.
    pub fn connect(&self, f: impl Fn() + 'static) {
        *self.on_outside.borrow_mut() = Some(Box::new(f));
    }

    /// The panel moved or changed size, in window coordinates. Call it each
    /// time the panel is placed.
    pub fn placed(&self, rect: Rect) {
        self.rect.set(rect);
        self.apply_region();
    }

    /// Call it first in `show()`, every time, before the window is mapped.
    pub fn opened(self: &Rc<Self>) {
        if self.open.replace(true) {
            return;
        }
        self.bar_press.set(None);
        let opening = self.opening.get() + 1;
        self.opening.set(opening);
        self.window.set_keyboard_mode(if hypr::socket().is_some() {
            KeyboardMode::Exclusive
        } else {
            KeyboardMode::OnDemand
        });
        self.apply_region();

        let (tx, rx) = async_channel::unbounded::<Msg>();
        let name = self.name.clone();
        std::thread::spawn(move || {
            let on_press = {
                let tx = tx.clone();
                move |p| {
                    let _ = tx.send_blocking(Msg::Press(p, hypr::layers().ok()));
                }
            };
            let _ = tx.send_blocking(Msg::Watching(watch(&name, on_press)));
        });
        let me = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                let Some(o) = Self::current(&me, opening) else {
                    break;
                };
                o.handle(msg);
            }
            // The reader holds a sender, so a `Presses` left in the queue
            // would keep itself alive.
            rx.close();
            while rx.try_recv().is_ok() {}
        });
    }

    /// Call it first in `hide()`: from here the drawer is only a picture.
    pub fn closing(&self) {
        if !self.open.replace(false) {
            return;
        }
        self.presses.borrow_mut().take();
        self.window.set_keyboard_mode(KeyboardMode::None);
        self.apply_region();
    }

    /// Call it before the process exits: removes the binds and waits for that
    /// (at most 800 ms), which [`closing`](Self::closing) leaves to a thread.
    pub fn shutdown(&self) {
        self.open.set(false);
        if let Some(p) = self.presses.borrow_mut().take() {
            p.close();
        }
    }

    /// Whether a toggle is the second half of a click on the bar that has
    /// already closed the drawer. Call it before opening on a toggle, and
    /// stay closed when it says so: the press closed the drawer, and the bar
    /// then runs its command for the same press.
    pub fn swallow_toggle(&self) -> bool {
        self.bar_press
            .take()
            .is_some_and(|t| t.elapsed() < SAME_CLICK)
    }

    /// The opening a message belongs to, unless it has been closed since.
    fn current(me: &Weak<Self>, opening: u64) -> Option<Rc<Self>> {
        let o = me.upgrade()?;
        (o.open.get() && o.opening.get() == opening).then_some(o)
    }

    fn handle(self: &Rc<Self>, msg: Msg) {
        match msg {
            Msg::Watching(p) => {
                *self.presses.borrow_mut() = p;
                self.apply_region();
            }
            // Without the layers a press on the panel looks like one outside.
            Msg::Press(_, None) => {}
            Msg::Press(p, Some(layers)) => {
                let own = layers.iter().find(|(_, l)| l.namespace == self.name);
                if let Some((_, l)) = own
                    && (self.rect.get().contains(p.x - l.x, p.y - l.y)
                        || on_popup(self.window.upcast_ref(), p.x - l.x, p.y - l.y))
                {
                    return;
                }
                // A bar, not wallpaper: levels 2 (top) and 3 (overlay).
                let on_bar = layers.iter().any(|(level, l)| {
                    l.namespace != self.name
                        && (level == "2" || level == "3")
                        && l.contains(p.x, p.y)
                });
                self.bar_press.set(on_bar.then(Instant::now));
                if let Some(f) = self.on_outside.borrow().as_ref() {
                    f();
                }
            }
        }
    }

    /// Takes the pointer on the panel while open, nowhere while closing, and
    /// everywhere when only the window itself can see an outside click.
    fn apply_region(&self) {
        let Some(surface) = self.window.surface() else {
            return;
        };
        let empty = || cairo::Region::create();
        if !self.open.get() {
            surface.set_input_region(Some(&empty()));
        } else if self.presses.borrow().is_some() && !has_touch(&surface) {
            let r = self.rect.get();
            if r.w <= 0.0 || r.h <= 0.0 {
                return;
            }
            surface.set_input_region(Some(&cairo::Region::create_rectangle(
                &cairo::RectangleInt::new(
                    r.x.floor() as i32,
                    r.y.floor() as i32,
                    r.w.ceil() as i32 + 1,
                    r.h.ceil() as i32 + 1,
                ),
            )));
        } else {
            surface.set_input_region(None);
        }
        // The region travels with the next frame.
        surface.queue_render();
    }
}

/// A touch screen is attached. Hyprland reports mouse presses only, so there
/// the window keeps the monitor: a tap outside closes the drawer, and is
/// spent.
fn has_touch(surface: &gtk::gdk::Surface) -> bool {
    surface
        .display()
        .default_seat()
        .is_some_and(|s| s.capabilities().contains(gtk::gdk::SeatCapabilities::TOUCH))
}

/// Whether a point is on an open popover or menu, which may reach past the
/// panel and is a surface of its own.
fn on_popup(w: &gtk::Widget, x: f64, y: f64) -> bool {
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(p) = c.downcast_ref::<gtk::Popover>()
            && p.is_mapped()
            && let Some(s) = p.surface().and_downcast::<gtk::gdk::Popup>()
        {
            let (px, py) = (s.position_x() as f64, s.position_y() as f64);
            if x >= px && y >= py && x < px + s.width() as f64 && y < py + s.height() as f64 {
                return true;
            }
        }
        if on_popup(&c, x, y) {
            return true;
        }
        child = c.next_sibling();
    }
    false
}
