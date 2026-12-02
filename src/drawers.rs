//! One drawer at a time, across apps.
//!
//! Each app's drawer process listens on a socket named after it in a shared
//! folder (`$XDG_RUNTIME_DIR/bar-anchor/drawers/<name>.sock`). When a drawer
//! opens it calls [`opened`], which writes `hide` to every other socket
//! there, so whatever drawer was open closes, whichever app it belongs to
//! and however this one was opened (a lamp, a key, the command line). There
//! is no list of apps: a new one joins by calling [`listen`] and [`opened`].
//!
//! The protocol is one line, `hide\n`, so an app in another language can
//! join with a few lines of its own (Signal Box does, in Go). A second line,
//! `opened <ns>\n`, says when the sender opened (nanoseconds since 1970): of
//! two drawers that open at the same moment, the one that opened last ignores
//! the other's `hide` and stays. The second line is optional: a receiver may
//! stop reading after `hide`, and a `hide` without a time always counts.
//!
//! A listener holds a lock on `<name>.lock` next to its socket. A socket
//! whose process is gone refuses the connection, and is removed by whoever
//! can take that lock.

use crate::ipc::Timed;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Error, ErrorKind, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a drawer gets to take the message before it is skipped.
const TIMEOUT: Duration = Duration::from_millis(300);

/// How long after `hide` the line with the time may come.
const SECOND_LINE: Duration = Duration::from_millis(50);

/// Two drawers this close opened at the same moment. Further apart, a `hide`
/// from an older opening means the clock was set, and it counts.
const SAME_MOMENT: Duration = Duration::from_secs(2);

/// The shared folder, or `None` without `XDG_RUNTIME_DIR`.
/// `BAR_ANCHOR_RUNTIME_DIR` moves it, for a development build that must leave
/// the installed drawers alone.
pub fn dir() -> Option<PathBuf> {
    if let Some(d) = crate::runtime_override() {
        return Some(d.join("drawers"));
    }
    let rt = std::env::var_os("XDG_RUNTIME_DIR")?;
    Some(PathBuf::from(rt).join("bar-anchor").join("drawers"))
}

/// When each drawer of this process last opened, by socket.
static OPENED: Mutex<BTreeMap<PathBuf, u64>> = Mutex::new(BTreeMap::new());

/// When another drawer last told one of this process to hide.
static TOLD: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether another drawer opened after `t`.
#[cfg_attr(not(feature = "gtk"), allow(dead_code))]
pub(crate) fn told_since(t: Instant) -> bool {
    TOLD.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some_and(|told| told >= t)
}

/// Listening for other drawers. Dropping it removes the socket.
#[derive(Debug)]
pub struct Listener {
    path: PathBuf,
    /// The socket file's device and inode.
    file: (u64, u64),
    socket: UnixListener,
    stop: Arc<AtomicBool>,
    _lock: File,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Linux wakes `accept` here; elsewhere a connection does.
        let _ = socket2::SockRef::from(&self.socket).shutdown(std::net::Shutdown::Both);
        if identity(&self.path).is_some_and(|f| f == self.file) {
            let _ = Timed::connect(&self.path, TIMEOUT);
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn identity(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::symlink_metadata(path).ok()?;
    Some((m.dev(), m.ino()))
}

/// Starts listening as `name` (the drawer's layer-shell namespace is a good
/// name). `on_hide` runs on a background thread each time another drawer
/// opens; send it to the UI thread from there. Keep the [`Listener`] for as
/// long as the drawer can open.
pub fn listen(name: &str, on_hide: impl Fn() + Send + 'static) -> std::io::Result<Listener> {
    let dir = dir().ok_or_else(|| Error::other("XDG_RUNTIME_DIR is not set"))?;
    listen_in(&dir, name, on_hide)
}

/// Tells every other drawer to close. Call it when this drawer opens; it
/// returns at once and does the work on a background thread.
pub fn opened(name: &str) {
    let Some(dir) = dir() else { return };
    let at = mark(&dir, name);
    let name = name.to_owned();
    std::thread::spawn(move || {
        tell(&dir, &name, at);
    });
}

fn socket(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.sock"))
}

/// Takes `<name>.lock`, or `None` when another process has it. The file
/// stays: removing it would let two processes lock two files of that name.
fn lock(sock: &Path) -> std::io::Result<Option<File>> {
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(sock.with_extension("lock"))?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

pub(crate) fn listen_in(
    dir: &Path,
    name: &str,
    on_hide: impl Fn() + Send + 'static,
) -> std::io::Result<Listener> {
    std::fs::create_dir_all(dir)?;
    let path = socket(dir, name);
    let taken = || {
        Error::new(
            ErrorKind::AddrInUse,
            format!("another {name} drawer is listening on {}", path.display()),
        )
    };
    let live = || Timed::connect(&path, TIMEOUT).is_ok();
    if live() {
        return Err(taken());
    }
    // A drawer cleaning up this socket holds the lock for a moment.
    let until = Instant::now() + TIMEOUT;
    let lock = loop {
        if let Some(l) = lock(&path)? {
            break l;
        }
        if Instant::now() >= until {
            return Err(taken());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    // A listener without the lock (an older build, another language).
    if live() {
        return Err(taken());
    }
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(&path)?;
    let file = identity(&path).ok_or_else(|| Error::other("the socket is gone"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let (accept, stopped, own) = (listener.try_clone()?, stop.clone(), path.clone());
    std::thread::spawn(move || {
        for conn in accept.incoming() {
            if stopped.load(Ordering::SeqCst) {
                break;
            }
            let Ok(conn) = conn else {
                // Out of file descriptors: accepting again at once would spin.
                std::thread::sleep(TIMEOUT / 10);
                continue;
            };
            if hides(&read_message(conn), opened_at(&own)) {
                *TOLD.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
                on_hide();
            }
        }
    });
    Ok(Listener {
        path,
        file,
        socket: listener,
        stop,
        _lock: lock,
    })
}

/// A message, as much of it as came in time. Never more than two short
/// lines, whatever the peer sends.
fn read_message(conn: UnixStream) -> Vec<u8> {
    let mut conn = Timed::new(conn, TIMEOUT);
    let mut buf = [0; 64];
    let mut n = 0;
    while n < buf.len() {
        match conn.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(m) => n += m,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
        match buf[..n].iter().filter(|b| **b == b'\n').count() {
            0 => {}
            // Enough to act on; the time follows at once or not at all.
            1 => conn.at_most(SECOND_LINE),
            _ => break,
        }
    }
    buf[..n].to_vec()
}

/// Whether a message closes a drawer that itself opened at `own`.
fn hides(message: &[u8], own: Option<u64>) -> bool {
    let text = String::from_utf8_lossy(message);
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("hide") {
        return false;
    }
    let theirs = lines
        .next()
        .and_then(|l| l.trim().strip_prefix("opened ")?.parse::<u64>().ok());
    match (own, theirs) {
        (Some(own), Some(theirs)) => {
            own <= theirs || Duration::from_nanos(own - theirs) >= SAME_MOMENT
        }
        _ => true,
    }
}

fn opened_at(sock: &Path) -> Option<u64> {
    let all = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    all.get(sock).copied()
}

/// Notes that `name` opens now.
fn mark(dir: &Path, name: &str) -> u64 {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    OPENED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(socket(dir, name), now);
    now
}

/// Sends `hide` to every drawer in `dir` but `name`, which opened at `at`;
/// returns how many took it. Sockets nobody listens on are removed.
fn tell(dir: &Path, name: &str, at: u64) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let own = socket(dir, name);
    let mut told = 0;
    for e in entries.flatten() {
        let path = e.path();
        if path == own || path.extension().is_none_or(|x| x != "sock") {
            continue;
        }
        match Timed::connect(&path, TIMEOUT) {
            Ok(mut s) => {
                if s.write_all(format!("hide\nopened {at}\n").as_bytes())
                    .is_ok()
                {
                    told += 1;
                }
            }
            Err(e) if e.kind() == ErrorKind::ConnectionRefused => remove_dead(&path),
            Err(_) => {}
        }
    }
    told
}

/// Removes a socket that refused a connection, unless its drawer is alive
/// after all: one between `bind` and `listen` refuses too.
fn remove_dead(path: &Path) {
    let Ok(Some(_lock)) = lock(path) else { return };
    if let Err(e) = Timed::connect(path, TIMEOUT)
        && e.kind() == ErrorKind::ConnectionRefused
    {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;
    use std::sync::mpsc;

    /// What `opened` does, without the thread.
    fn opened_in(dir: &Path, name: &str) -> usize {
        let at = mark(dir, name);
        tell(dir, name, at)
    }

    fn hides_seen(rx: &mpsc::Receiver<()>) -> usize {
        std::thread::sleep(Duration::from_millis(150));
        rx.try_iter().count()
    }

    #[test]
    fn opening_one_hides_the_others_but_not_itself() {
        let dir = Scratch::new("others");
        let (tx, rx) = mpsc::channel();
        let mut keep = vec![];
        for name in ["tannoy", "roundhouse", "logbook"] {
            let tx = tx.clone();
            keep.push(listen_in(&dir, name, move || tx.send(name).unwrap()).unwrap());
        }
        for _ in 0..3 {
            assert_eq!(opened_in(&dir, "tannoy"), 2);
            let mut got: Vec<_> = (0..2)
                .map(|_| rx.recv_timeout(TIMEOUT * 3).unwrap())
                .collect();
            got.sort();
            assert_eq!(got, ["logbook", "roundhouse"]);
        }
        assert!(
            rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "tannoy hid itself"
        );
    }

    #[test]
    fn only_sockets_are_written_to() {
        let dir = Scratch::new("ext");
        let (tx, rx) = mpsc::channel();
        let _l = listen_in(&dir, "tannoy", move || tx.send(()).unwrap()).unwrap();
        let _other = UnixListener::bind(dir.join("other.old")).unwrap();
        assert_eq!(opened_in(&dir, "waybill"), 1);
        assert_eq!(hides_seen(&rx), 1);
    }

    #[test]
    fn a_dead_drawer_is_cleaned_up() {
        let dir = Scratch::new("dead");
        // A socket file left by a process that is gone.
        drop(UnixListener::bind(socket(&dir, "tablet")).unwrap());
        assert!(socket(&dir, "tablet").exists());
        assert_eq!(opened_in(&dir, "waybill"), 0);
        assert!(!socket(&dir, "tablet").exists());
    }

    #[test]
    fn a_drawer_that_is_starting_is_left_alone() {
        let dir = Scratch::new("starting");
        // Bound, not listening yet, and it has the lock.
        drop(UnixListener::bind(socket(&dir, "tablet")).unwrap());
        let held = lock(&socket(&dir, "tablet")).unwrap().unwrap();
        assert_eq!(opened_in(&dir, "waybill"), 0);
        assert!(socket(&dir, "tablet").exists());
        drop(held);
        assert_eq!(opened_in(&dir, "waybill"), 0);
        assert!(!socket(&dir, "tablet").exists());
    }

    #[test]
    fn a_crashed_drawer_s_socket_is_taken_over() {
        let dir = Scratch::new("crashed");
        drop(UnixListener::bind(socket(&dir, "tablet")).unwrap());
        let (tx, rx) = mpsc::channel();
        let _l = listen_in(&dir, "tablet", move || tx.send(()).unwrap()).unwrap();
        assert_eq!(opened_in(&dir, "waybill"), 1);
        assert_eq!(hides_seen(&rx), 1);
    }

    #[test]
    fn a_second_listener_with_the_same_name_is_refused() {
        let dir = Scratch::new("twice");
        let _first = listen_in(&dir, "layover", || {}).unwrap();
        let err = listen_in(&dir, "layover", || {}).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AddrInUse);
        // One that has not bound its socket yet, too.
        let _held = lock(&socket(&dir, "tannoy")).unwrap().unwrap();
        let err = listen_in(&dir, "tannoy", || {}).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AddrInUse);
    }

    #[test]
    fn of_many_that_start_at_once_over_a_dead_socket_one_wins() {
        for round in 0..20 {
            let dir = Scratch::new("race");
            drop(UnixListener::bind(socket(&dir, "layover")).unwrap());
            let gate = std::sync::Barrier::new(4);
            let got: Vec<_> = std::thread::scope(|s| {
                let all: Vec<_> = (0..4)
                    .map(|_| {
                        s.spawn(|| {
                            gate.wait();
                            listen_in(&dir, "layover", || {}).ok()
                        })
                    })
                    .collect();
                all.into_iter().filter_map(|t| t.join().unwrap()).collect()
            });
            assert_eq!(got.len(), 1, "round {round}");
            assert_eq!(opened_in(&dir, "waybill"), 1, "round {round}");
        }
    }

    #[test]
    fn dropping_the_listener_removes_its_socket_and_stops() {
        let dir = Scratch::new("drop");
        let (tx, rx) = mpsc::channel();
        let l = listen_in(&dir, "timetable", move || tx.send(()).unwrap()).unwrap();
        assert!(socket(&dir, "timetable").exists());
        drop(l);
        assert!(!socket(&dir, "timetable").exists());
        // The thread ends, and the sender it held with it.
        assert_eq!(
            rx.recv_timeout(TIMEOUT * 3),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        listen_in(&dir, "timetable", || {}).unwrap();
    }

    #[test]
    fn dropping_the_listener_leaves_another_s_socket() {
        let dir = Scratch::new("replaced");
        let l = listen_in(&dir, "timetable", || {}).unwrap();
        // Something without the lock took the name.
        std::fs::rename(socket(&dir, "timetable"), dir.join("old")).unwrap();
        let _other = UnixListener::bind(socket(&dir, "timetable")).unwrap();
        drop(l);
        assert!(socket(&dir, "timetable").exists());
    }

    #[test]
    fn no_folder_means_nobody_to_tell() {
        let dir = Scratch::new("none");
        assert_eq!(opened_in(&dir.join("missing"), "tannoy"), 0);
    }

    #[test]
    fn a_bad_peer_does_not_hold_up_the_rest() {
        let dir = Scratch::new("bad");
        let (tx, rx) = mpsc::channel();
        let _l = listen_in(&dir, "tablet", move || tx.send(()).unwrap()).unwrap();
        let connect = || UnixStream::connect(socket(&dir, "tablet")).unwrap();
        // One that never stops, one that drips.
        let mut endless = connect();
        std::thread::spawn(move || while endless.write_all(&[b'x'; 4096]).is_ok() {});
        let mut drip = connect();
        std::thread::spawn(move || {
            while drip.write_all(b"x").is_ok() {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        std::thread::sleep(Duration::from_millis(20));
        let start = Instant::now();
        connect().write_all(b"hide\n").unwrap();
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_message_is_read_whole_and_no_further() {
        let read = |parts: &[&str], close: bool| {
            let (a, mut b) = UnixStream::pair().unwrap();
            for p in parts {
                b.write_all(p.as_bytes()).unwrap();
            }
            let keep = (!close).then_some(b);
            let start = Instant::now();
            let m = String::from_utf8(read_message(a)).unwrap();
            drop(keep);
            (m, start.elapsed())
        };
        assert_eq!(read(&["hide\n"], true).0, "hide\n");
        assert_eq!(read(&["hide"], true).0, "hide");
        let (m, t) = read(&["hide\n", "opened 12\n"], false);
        assert_eq!(m, "hide\nopened 12\n");
        assert!(t < SECOND_LINE, "waited for nothing");
        // An old peer that keeps its end open costs the short wait only.
        let (m, t) = read(&["hide\n"], false);
        assert_eq!(m, "hide\n");
        assert!(t < TIMEOUT);
        assert_eq!(read(&[&"x".repeat(500)], false).0.len(), 64);
    }

    #[test]
    fn the_one_that_opened_last_stays() {
        let t = 1_000_000_000_000;
        assert!(hides(b"hide\n", None));
        assert!(hides(b"hide\n", Some(t)), "an older app sends no time");
        assert!(hides(b"hide", None));
        assert!(hides(b"hide\nopened 1000000000001\n", Some(t)));
        assert!(!hides(b"hide\nopened 999999999999\n", Some(t)));
        assert!(hides(b"hide\nopened 999999999999\n", None));
        // Not the same moment: the clock was set back.
        assert!(hides(b"hide\nopened 1\n", Some(t)));
        assert!(hides(b"hide\nopened soon\n", Some(t)));
        assert!(!hides(b"show\n", None));
        assert!(!hides(b"", None));
    }

    #[test]
    fn of_two_that_open_at_once_one_stays() {
        for _ in 0..10 {
            let dir = Scratch::new("both");
            let (atx, a) = mpsc::channel();
            let (btx, b) = mpsc::channel();
            let _a = listen_in(&dir, "a", move || atx.send(()).unwrap()).unwrap();
            let _b = listen_in(&dir, "b", move || btx.send(()).unwrap()).unwrap();
            // Both are up before either has told the other.
            let (at, bt) = (mark(&dir, "a"), mark(&dir, "b"));
            assert_ne!(at, bt);
            tell(&dir, "a", at);
            tell(&dir, "b", bt);
            assert_eq!((hides_seen(&a), hides_seen(&b)), (1, 0));
        }
    }

    #[test]
    fn being_told_is_remembered() {
        let dir = Scratch::new("told");
        let (tx, rx) = mpsc::channel();
        let _l = listen_in(&dir, "a", move || tx.send(()).unwrap()).unwrap();
        let before = Instant::now();
        opened_in(&dir, "b");
        rx.recv_timeout(TIMEOUT * 3).unwrap();
        assert!(told_since(before));
        assert!(!told_since(Instant::now() + Duration::from_secs(60)));
    }
}
