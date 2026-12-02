//! Asks Hyprland where the bar is and where the click happened, by talking to
//! its IPC socket directly (no `hyprctl` processes).

use crate::{Anchor, Edge};
use anyhow::{Result, anyhow};
use serde::Deserialize;
use std::collections::BTreeMap;
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::PathBuf;

pub fn socket() -> Option<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
    let mut candidates = vec![];
    if let Ok(rt) = std::env::var("XDG_RUNTIME_DIR") {
        candidates.push(
            PathBuf::from(rt)
                .join("hypr")
                .join(&sig)
                .join(".socket.sock"),
        );
    }
    candidates.push(PathBuf::from("/tmp/hypr").join(&sig).join(".socket.sock"));
    candidates.into_iter().find(|p| p.exists())
}

#[cfg(not(unix))]
pub fn query(_cmd: &str) -> Result<String> {
    Err(anyhow!("Hyprland only runs on Linux"))
}

/// Sends one command and returns the reply, in at most 800 ms.
#[cfg(unix)]
pub fn query(cmd: &str) -> Result<String> {
    let path = socket().ok_or_else(|| anyhow!("not running under Hyprland"))?;
    query_at(&path, cmd)
}

#[cfg(unix)]
pub(crate) fn query_at(path: &std::path::Path, cmd: &str) -> Result<String> {
    let mut s = crate::ipc::Timed::connect(path, crate::ipc::TIMEOUT)?;
    s.write_all(cmd.as_bytes())?;
    let mut out = String::new();
    s.take(crate::ipc::MAX_REPLY).read_to_string(&mut out)?;
    Ok(out)
}

/// The Wayland display the Hyprland at `socket` serves: the second line of
/// the lock file next to it.
pub(crate) fn display(socket: &std::path::Path) -> Option<String> {
    let lock = std::fs::read_to_string(socket.with_file_name("hyprland.lock")).ok()?;
    let name = lock.lines().nth(1)?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[derive(Debug, Clone, Deserialize)]
pub struct Monitor {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default)]
    pub transform: i64,
    #[serde(default)]
    pub reserved: Vec<f64>,
    #[serde(default)]
    pub focused: bool,
}

fn one() -> f64 {
    1.0
}

impl Monitor {
    /// Size in layout (logical) pixels.
    pub fn logical(&self) -> (f64, f64) {
        let s = if self.scale > 0.0 { self.scale } else { 1.0 };
        let (w, h) = unscaled(self.width, self.height, s);
        if self.transform % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        let (w, h) = self.logical();
        x >= self.x && x < self.x + w && y >= self.y && y < self.y + h
    }
}

/// A mode's size in layout pixels. Hyprland only takes scales in 120ths that
/// leave whole pixels, but up to 0.56 it printed them with two decimals:
/// 1.33 for 160/120. The scale it meant is the 120th nearby that comes out
/// whole.
fn unscaled(w: f64, h: f64, scale: f64) -> (f64, f64) {
    let off = |s: f64| {
        let (w, h) = (w / s, h / s);
        (w - w.round()).abs().max((h - h.round()).abs())
    };
    let near = |s: f64| off(s) < 0.02;
    let meant = if near(scale) {
        Some(scale)
    } else {
        // Two candidates at most, since the rounding is under 0.6 of a step.
        let k = (scale * 120.0).round();
        [k - 1.0, k, k + 1.0]
            .into_iter()
            .map(|k| k / 120.0)
            .filter(|s| *s > 0.0 && (s - scale).abs() < 0.0051 && near(*s))
            .min_by(|a, b| off(*a).total_cmp(&off(*b)))
    };
    match meant {
        Some(s) => ((w / s).round(), (h / s).round()),
        None => (w / scale, h / scale),
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Layer {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub namespace: String,
}

impl Layer {
    /// Whether a point in layout coordinates is on the surface.
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Debug, Clone, Deserialize)]
struct MonitorLayers {
    levels: BTreeMap<String, Vec<Layer>>,
}

#[derive(Debug, Clone, Deserialize)]
struct CursorPos {
    x: f64,
    y: f64,
}

/// Every layer surface, with the level it is on ("0" background to "3"
/// overlay).
pub fn layers() -> Result<Vec<(String, Layer)>> {
    parse_layers(&query("j/layers")?)
}

pub(crate) fn parse_layers(json: &str) -> Result<Vec<(String, Layer)>> {
    let all: BTreeMap<String, MonitorLayers> = serde_json::from_str(json)?;
    Ok(all
        .into_values()
        .flat_map(|m| m.levels)
        .flat_map(|(level, ls)| ls.into_iter().map(move |l| (level.clone(), l)))
        .collect())
}

/// Works out the anchor from raw IPC replies. Split out so it can be tested
/// against recorded output.
pub fn compute_anchor(
    cursor_json: &str,
    monitors_json: &str,
    layers_json: &str,
    namespace: &str,
    center: bool,
) -> Result<Anchor> {
    let monitors: Vec<Monitor> = serde_json::from_str(monitors_json)?;
    let cursor: Option<CursorPos> = serde_json::from_str(cursor_json).ok();
    let mon = match &cursor {
        Some(c) => {
            let at = || monitors.iter().filter(|m| m.contains(c.x, c.y));
            at().find(|m| m.focused).or_else(|| at().next())
        }
        None => None,
    }
    .or_else(|| monitors.iter().find(|m| m.focused))
    .or_else(|| monitors.first())
    .ok_or_else(|| anyhow!("no monitors"))?;
    let (w, h) = mon.logical();
    let mut reserved = [0.0; 4];
    for (i, r) in mon.reserved.iter().take(4).enumerate() {
        reserved[i] = *r;
    }
    let (cx, cy) = match &cursor {
        Some(c) => (c.x - mon.x, c.y - mon.y),
        None => (w / 2.0, h / 2.0),
    };

    let layers: BTreeMap<String, MonitorLayers> =
        serde_json::from_str(layers_json).unwrap_or_default();
    let bar = layers.get(&mon.name).and_then(|ml| {
        ml.levels
            .values()
            .flatten()
            .find(|l| l.namespace == namespace)
            .cloned()
    });
    let edge = match bar {
        Some(b) => {
            let (bx, by) = (b.x - mon.x, b.y - mon.y);
            if b.w >= b.h {
                if by + b.h / 2.0 < h / 2.0 {
                    Edge::Top
                } else {
                    Edge::Bottom
                }
            } else if bx + b.w / 2.0 < w / 2.0 {
                Edge::Left
            } else {
                Edge::Right
            }
        }
        None => {
            // No bar found: the side with the largest reserved space.
            let idx = (0..4)
                .max_by(|a, b| reserved[*a].partial_cmp(&reserved[*b]).unwrap())
                .unwrap_or(3);
            if reserved[idx] <= 0.0 {
                Edge::Bottom
            } else {
                [Edge::Left, Edge::Top, Edge::Right, Edge::Bottom][idx]
            }
        }
    };
    Ok(Anchor {
        monitor: Some(mon.name.clone()),
        edge,
        x: cx,
        y: cy,
        width: w,
        height: h,
        reserved,
        center,
        physical: false,
    })
}

/// Queries Hyprland for the current anchor. `None` outside Hyprland.
pub fn anchor(namespace: &str, center: bool) -> Option<Anchor> {
    socket()?;
    let cursor = query("j/cursorpos").unwrap_or_default();
    let monitors = query("j/monitors").ok()?;
    let layers = query("j/layers").unwrap_or_default();
    let cursor = if center { String::new() } else { cursor };
    compute_anchor(&cursor, &monitors, &layers, namespace, center).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITORS: &str = r#"[
      {"name":"DP-3","x":0,"y":0,"width":2560,"height":1440,"scale":1.0,"transform":0,"reserved":[0,0,0,24],"focused":false},
      {"name":"DP-2","x":2560,"y":0,"width":2560,"height":1440,"scale":1.0,"transform":0,"reserved":[0,0,0,24],"focused":true}
    ]"#;
    const LAYERS: &str = r#"{
      "DP-2":{"levels":{"0":[],"2":[{"address":"0x1","x":2560,"y":1416,"w":2560,"h":24,"namespace":"waybar","pid":1}]}},
      "DP-3":{"levels":{"2":[{"address":"0x2","x":0,"y":1416,"w":2560,"h":24,"namespace":"waybar","pid":1}]}}
    }"#;

    #[test]
    fn bottom_bar_click() {
        let a =
            compute_anchor(r#"{"x":4870,"y":1428}"#, MONITORS, LAYERS, "waybar", false).unwrap();
        assert_eq!(a.monitor.as_deref(), Some("DP-2"));
        assert_eq!(a.edge, Edge::Bottom);
        assert_eq!(a.x, 2310.0);
        assert_eq!(a.reserved, [0.0, 0.0, 0.0, 24.0]);
        assert_eq!(a.width, 2560.0);
    }

    #[test]
    fn top_and_side_bars() {
        let top =
            r#"{"DP-3":{"levels":{"2":[{"x":0,"y":0,"w":2560,"h":30,"namespace":"waybar"}]}}}"#;
        let a = compute_anchor(r#"{"x":100,"y":10}"#, MONITORS, top, "waybar", false).unwrap();
        assert_eq!(a.edge, Edge::Top);
        let left =
            r#"{"DP-3":{"levels":{"2":[{"x":0,"y":0,"w":40,"h":1440,"namespace":"waybar"}]}}}"#;
        let a = compute_anchor(r#"{"x":10,"y":700}"#, MONITORS, left, "waybar", false).unwrap();
        assert_eq!(a.edge, Edge::Left);
    }

    #[test]
    fn no_bar_falls_back_to_reserved() {
        let a = compute_anchor(r#"{"x":10,"y":10}"#, MONITORS, "{}", "waybar", false).unwrap();
        assert_eq!(a.edge, Edge::Bottom);
        let a = compute_anchor("", MONITORS, LAYERS, "waybar", true).unwrap();
        assert_eq!(a.monitor.as_deref(), Some("DP-2"));
        assert!(a.center);
    }

    #[test]
    fn scaled_monitor() {
        let m = r#"[{"name":"eDP-1","x":0,"y":0,"width":2880,"height":1800,"scale":2.0,"reserved":[0,32,0,0]}]"#;
        let a = compute_anchor(r#"{"x":700,"y":5}"#, m, "{}", "waybar", false).unwrap();
        assert_eq!(a.width, 1440.0);
        assert_eq!(a.edge, Edge::Top);
    }
}
