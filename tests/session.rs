//! The parts that go by the environment, against fake compositors. One test,
//! since the environment belongs to the whole process.
#![cfg(target_os = "linux")]

use bar_anchor::{BarHint, Edge};
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(5);

fn set(key: &str, value: impl AsRef<std::ffi::OsStr>) {
    // SAFETY: nothing else in this process reads the environment meanwhile.
    unsafe { std::env::set_var(key, value) }
}

fn unset(key: &str) {
    // SAFETY: as above.
    unsafe { std::env::remove_var(key) }
}

fn hyprland(dir: &Path, log: Arc<Mutex<Vec<String>>>) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("hyprland.lock"), "1\nwayland-1\n").unwrap();
    let events = UnixListener::bind(dir.join(".socket2.sock")).unwrap();
    std::thread::spawn(move || {
        let mut held = vec![];
        for s in events.incoming() {
            held.push(s);
        }
    });
    let l = UnixListener::bind(dir.join(".socket.sock")).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut buf = [0; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let cmd = String::from_utf8_lossy(&buf[..n]).into_owned();
            let reply = match cmd.as_str() {
                "j/cursorpos" => r#"{"x":100,"y":5}"#,
                "j/monitors" => {
                    r#"[{"name":"DP-1","x":0,"y":0,"width":1000,"height":800,"reserved":[0,30,0,0]},
                        {"name":"DP-2","x":1000,"y":0,"width":1000,"height":800,"focused":true}]"#
                }
                "j/layers" => {
                    r#"{"DP-1":{"levels":{"2":[{"x":0,"y":0,"w":1000,"h":30,"namespace":"waybar"}]}}}"#
                }
                _ => "ok",
            };
            log.lock().unwrap().push(cmd);
            let _ = s.write_all(reply.as_bytes());
        }
    });
}

fn sway(path: &Path) {
    let l = UnixListener::bind(path).unwrap();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut head = [0; 14];
            if s.read_exact(&mut head).is_err() {
                continue;
            }
            let body: &[u8] = match head[10] {
                3 => include_bytes!("../fixtures/sway-outputs.json"),
                _ => include_bytes!("../fixtures/sway-workspaces.json"),
            };
            let mut out = b"i3-ipc".to_vec();
            out.extend((body.len() as u32).to_ne_bytes());
            out.extend(&head[10..]);
            out.extend(body);
            let _ = s.write_all(&out);
        }
    });
}

#[test]
fn finds_its_way_by_the_environment() {
    let dir = std::env::temp_dir().join(format!("ba-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for k in [
        "SWAYSOCK",
        "NIRI_SOCKET",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "BAR_ANCHOR_RUNTIME_DIR",
    ] {
        unset(k);
    }
    set("WAYLAND_DISPLAY", "wayland-1");
    set("XDG_RUNTIME_DIR", &dir);
    let monitor =
        |center| bar_anchor::anchor("waybar", BarHint::default(), center).and_then(|a| a.monitor);

    // Nothing to ask.
    assert_eq!(bar_anchor::compositor(), None);
    assert_eq!(monitor(false), None);

    // Hyprland.
    let log = Arc::new(Mutex::new(vec![]));
    hyprland(&dir.join("hypr/live"), log.clone());
    set("HYPRLAND_INSTANCE_SIGNATURE", "live");
    assert_eq!(bar_anchor::compositor(), Some("Hyprland"));
    let a = bar_anchor::anchor("waybar", BarHint::default(), false).unwrap();
    assert_eq!((a.monitor.as_deref(), a.edge), (Some("DP-1"), Edge::Top));
    assert_eq!((a.x, a.y), (100.0, 5.0));
    // Centered, it is the focused monitor that counts, not the cursor's.
    assert_eq!(monitor(true).as_deref(), Some("DP-2"));

    // sway started inside it.
    let sock = dir.join("sway.sock");
    sway(&sock);
    set("SWAYSOCK", &sock);
    assert_eq!(bar_anchor::compositor(), Some("Hyprland"));
    set("WAYLAND_DISPLAY", "wayland-2");
    assert_eq!(bar_anchor::compositor(), Some("sway"));
    assert_eq!(monitor(false).as_deref(), Some("WL-2"));
    assert!(bar_anchor::press::watch("drawer", |_| {}).is_none());

    // It answers but won't say: the outer session's monitors are no help.
    let mute = dir.join("mute.sock");
    let l = UnixListener::bind(&mute).unwrap();
    std::thread::spawn(move || l.incoming().for_each(drop));
    set("SWAYSOCK", &mute);
    assert_eq!(monitor(false), None);
    set("SWAYSOCK", &sock);

    // sway, and what a Hyprland that crashed left behind.
    let dead = dir.join("hypr/dead");
    std::fs::create_dir_all(&dead).unwrap();
    drop(UnixListener::bind(dead.join(".socket.sock")).unwrap());
    set("HYPRLAND_INSTANCE_SIGNATURE", "dead");
    set("WAYLAND_DISPLAY", "wayland-1");
    assert_eq!(bar_anchor::compositor(), Some("sway"));
    assert_eq!(monitor(false).as_deref(), Some("WL-2"));

    // Drawers go by the runtime folder, or the development one.
    unset("SWAYSOCK");
    set("HYPRLAND_INSTANCE_SIGNATURE", "live");
    let usual = dir.join("bar-anchor/drawers");
    assert_eq!(bar_anchor::drawers::dir(), Some(usual.clone()));
    set("BAR_ANCHOR_RUNTIME_DIR", "");
    assert_eq!(bar_anchor::drawers::dir(), Some(usual));
    let bound = |log: &Arc<Mutex<Vec<String>>>| {
        let l = log.lock().unwrap();
        l.iter().rfind(|c| c.contains("hl.bind")).unwrap().clone()
    };
    bar_anchor::press::watch("drawer", |_| {}).unwrap().close();
    assert!(bound(&log).contains("__bar_anchor_drawer\""));
    let dev = dir.join("dev");
    set("BAR_ANCHOR_RUNTIME_DIR", &dev);
    assert_eq!(bar_anchor::drawers::dir(), Some(dev.join("drawers")));
    bar_anchor::press::watch("drawer", |_| {}).unwrap().close();
    assert!(bound(&log).contains("__bar_anchor_drawer-"));
    assert!(log.lock().unwrap().last().unwrap().contains(".id=="));

    let (tx, rx) = mpsc::channel();
    let _l = bar_anchor::drawers::listen("one", move || tx.send(()).unwrap()).unwrap();
    assert!(dev.join("drawers/one.sock").exists());
    bar_anchor::drawers::opened("two");
    rx.recv_timeout(WAIT).unwrap();
    bar_anchor::drawers::opened("one");
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
