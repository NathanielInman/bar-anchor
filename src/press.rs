//! Mouse presses anywhere on screen, without taking them.
//!
//! A drawer that closes on an outside click used to cover the whole monitor
//! to see that click, so the click never reached what was under it, and a
//! click on another monitor was never seen at all. Hyprland can report a
//! press and still deliver it: while a drawer is open, [`watch`] binds the
//! mouse buttons to a non-consuming event and listens for it on the event
//! socket. The binds go when the [`Presses`] is dropped.
//!
//! sway and niri have no such event, so [`watch`] returns `None` there and
//! the drawer keeps its monitor-wide surface.

use crate::hypr;
use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU64, Ordering};

/// One press, in Hyprland's layout coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Press {
    pub x: f64,
    pub y: f64,
}

/// Watching for presses. Dropping it removes the binds.
#[derive(Debug)]
pub struct Presses {
    name: String,
    id: String,
    events: UnixStream,
    closed: bool,
}

impl Presses {
    /// Removes the binds and waits until Hyprland has, at most 800 ms. For a
    /// process about to exit: dropping does it on a thread, which the exit
    /// would stop, leaving the binds in Hyprland.
    pub fn close(mut self) {
        self.closed = true;
        let _ = self.events.shutdown(std::net::Shutdown::Both);
        let _ = hypr::query(&format!("eval {}", unbind_code(&self.name, &self.id)));
    }
}

impl Drop for Presses {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        let _ = self.events.shutdown(std::net::Shutdown::Both);
        let code = unbind_code(&self.name, &self.id);
        // The compositor may be busy; closing must not wait for it.
        std::thread::spawn(move || {
            let _ = hypr::query(&format!("eval {code}"));
        });
    }
}

/// Starts reporting every mouse press to `on_press`, on a background thread,
/// until the returned [`Presses`] is dropped. `name` is the drawer's
/// layer-shell namespace. `None` when the compositor can't report presses.
pub fn watch(name: &str, on_press: impl Fn(Press) + Send + 'static) -> Option<Presses> {
    let name = scoped(name, crate::runtime_override().as_deref());
    let path = hypr::socket()?.with_file_name(".socket2.sock");
    let events = UnixStream::connect(path).ok()?;
    let reader = events.try_clone().ok()?;
    // A drawer that closes and opens again can have its old binds removed
    // after its new ones are made; the id keeps that from taking both.
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let id = format!(
        "{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    );
    bind(&name, &id)?;
    let (n, i) = (name.clone(), id.clone());
    std::thread::spawn(move || {
        for line in BufReader::new(reader).split(b'\n') {
            let Ok(line) = line else { break };
            let line = String::from_utf8_lossy(&line);
            if let Some(p) = parse(&line, &n) {
                on_press(p);
            } else if line.starts_with("configreloaded>>") {
                // A reload drops every bind made at run time.
                bind(&n, &i);
            }
        }
    });
    Some(Presses {
        name,
        id,
        events,
        closed: false,
    })
}

/// The name binds and press events go by: the drawer's, safe to put in Lua,
/// plus a hash of `BAR_ANCHOR_RUNTIME_DIR` when that is set, so a development
/// drawer neither clears the installed one's binds nor hears its presses.
fn scoped(name: &str, runtime: Option<&std::path::Path>) -> String {
    let name: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c))
        .collect();
    match runtime {
        Some(dir) => {
            let mut h: u32 = 0x811c_9dc5;
            for b in dir.as_os_str().as_encoded_bytes() {
                h = (h ^ *b as u32).wrapping_mul(0x0100_0193);
            }
            format!("{name}-{h:08x}")
        }
        None => name,
    }
}

/// The table in Hyprland's Lua state that holds one drawer's binds.
fn table(name: &str) -> String {
    format!("_G[\"__bar_anchor_{name}\"]")
}

/// Removes one opening's binds, and only those: `hl.unbind` goes by key and
/// would take the user's own mouse binds with it.
fn unbind_code(name: &str, id: &str) -> String {
    let t = table(name);
    format!("if {t} and {t}.id==\"{id}\" then {} end", clear_code(&t))
}

fn clear_code(t: &str) -> String {
    format!("for _,b in ipairs({t}) do pcall(function() b:remove() end) end {t}=nil")
}

/// Binds the mouse buttons, replacing any a crashed drawer left behind. The
/// bind reads the cursor itself, so a drawer that is slow to look still
/// learns where the press was.
fn bind(name: &str, id: &str) -> Option<()> {
    let t = table(name);
    let code = format!(
        "if {t} then {} end {t}={{id=\"{id}\"}} for _,k in ipairs({{272,273,274}}) do \
         table.insert({t}, hl.bind(\"mouse:\"..k, function() \
         local c=hl.get_cursor_pos() \
         if c then hl.dispatch(hl.dsp.event(\"bar-anchor-press {name} \"..c.x..\" \"..c.y)) end end, \
         {{non_consuming=true, ignore_mods=true, transparent=true, description=\"bar-anchor: a press outside closes {name}\"}})) end",
        clear_code(&t)
    );
    match hypr::query(&format!("eval {code}")) {
        Ok(r) if r.trim() == "ok" => Some(()),
        // Hyprland before the Lua config (0.55) has no eval.
        _ => None,
    }
}

/// A press out of one line of the event socket.
fn parse(line: &str, name: &str) -> Option<Press> {
    let mut w = line
        .strip_prefix("custom>>bar-anchor-press ")?
        .split_ascii_whitespace();
    if w.next()? != name {
        return None;
    }
    Some(Press {
        x: w.next()?.parse().ok()?,
        y: w.next()?.parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_its_own_presses() {
        let p = parse("custom>>bar-anchor-press tannoy 2000.5 -40", "tannoy");
        assert_eq!(
            p,
            Some(Press {
                x: 2000.5,
                y: -40.0
            })
        );
        assert_eq!(
            parse("custom>>bar-anchor-press waybill 1 2", "tannoy"),
            None
        );
        assert_eq!(parse("custom>>bar-anchor-press tannoy 1", "tannoy"), None);
        assert_eq!(parse("custom>>something else", "tannoy"), None);
        assert_eq!(parse("workspace>>2", "tannoy"), None);
    }

    #[test]
    fn a_moved_runtime_dir_has_its_own_binds() {
        use std::path::Path;
        assert_eq!(scoped("tan\"noy", None), "tannoy");
        let dev = scoped("tannoy", Some(Path::new("/tmp/dev")));
        assert!(dev.starts_with("tannoy-"));
        assert_ne!(dev, scoped("tannoy", Some(Path::new("/tmp/other"))));
        assert_eq!(parse("custom>>bar-anchor-press tannoy 1 2", &dev), None);
    }

    #[test]
    fn unbinds_only_its_own_table() {
        let code = unbind_code("tannoy", "12-3");
        assert!(code.contains("__bar_anchor_tannoy"));
        assert!(code.contains("12-3"));
        assert!(!code.contains("hl.unbind"));
    }
}
