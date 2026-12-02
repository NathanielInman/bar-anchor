//! Placement math: where the panel goes next to the bar, horizontally
//! centered on the click and clamped to the screen, and the point the open
//! animation scales from.

use crate::{Anchor, Edge};

/// Distance the panel keeps from the screen's side edges.
pub const SIDE_MARGIN: f64 = 10.0;

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

/// Where the panel goes, given the surface size and the anchor. Returns the
/// panel rectangle and the scale origin in panel coordinates.
pub fn place(
    anchor: Option<&Anchor>,
    sw: f64,
    sh: f64,
    pw: f64,
    ph: f64,
    gap: f64,
) -> (Rect, (f64, f64)) {
    let pw = pw.min(sw - 2.0 * SIDE_MARGIN).max(1.0);
    // What the bar covers beyond the space it reserves is not the panel's.
    let inset = anchor.filter(|a| !a.center).map_or(0.0, |a| a.inset);
    let (pw, ph) = match anchor.map(|a| a.edge) {
        Some(Edge::Left | Edge::Right) => (
            pw.min(sw - inset - 2.0 * gap.max(SIDE_MARGIN)).max(1.0),
            ph.min(sh - 2.0 * gap).max(1.0),
        ),
        _ => (pw, ph.min(sh - inset - 2.0 * gap).max(1.0)),
    };
    let clamp_x = |x: f64| x.clamp(SIDE_MARGIN, (sw - pw - SIDE_MARGIN).max(SIDE_MARGIN));
    let clamp_y = |y: f64| y.clamp(gap, (sh - ph - gap).max(gap));
    let a = match anchor {
        Some(a) if !a.center => a,
        _ => {
            let x = (sw - pw) / 2.0;
            let y = ((sh - ph) / 2.0 * 0.85).max(gap);
            return (Rect { x, y, w: pw, h: ph }, (pw / 2.0, ph / 2.0));
        }
    };
    // The surface starts after the space other surfaces reserve.
    let lx = a.x - a.reserved[0];
    let ly = a.y - a.reserved[1];
    let off = gap + inset;
    match a.edge {
        Edge::Bottom => {
            let x = clamp_x(lx - pw / 2.0);
            let y = sh - off - ph;
            (
                Rect { x, y, w: pw, h: ph },
                ((lx - x).clamp(0.0, pw), ph + off),
            )
        }
        Edge::Top => {
            let x = clamp_x(lx - pw / 2.0);
            let y = off;
            (Rect { x, y, w: pw, h: ph }, ((lx - x).clamp(0.0, pw), -off))
        }
        Edge::Left => {
            let y = clamp_y(ly - ph / 2.0);
            let x = off;
            (Rect { x, y, w: pw, h: ph }, (-off, (ly - y).clamp(0.0, ph)))
        }
        Edge::Right => {
            let y = clamp_y(ly - ph / 2.0);
            let x = sw - off - pw;
            (
                Rect { x, y, w: pw, h: ph },
                (pw + off, (ly - y).clamp(0.0, ph)),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(edge: Edge, x: f64, y: f64) -> Anchor {
        Anchor {
            edge,
            x,
            y,
            reserved: [0.0, 0.0, 0.0, 24.0],
            width: 2560.0,
            height: 1440.0,
            ..Default::default()
        }
    }

    #[test]
    fn bottom_right_click_clamps() {
        let (r, o) = place(
            Some(&anchor(Edge::Bottom, 2500.0, 1428.0)),
            2560.0,
            1416.0,
            640.0,
            400.0,
            8.0,
        );
        assert_eq!(r.x, 2560.0 - 640.0 - SIDE_MARGIN);
        assert_eq!(r.y, 1416.0 - 8.0 - 400.0);
        assert_eq!(o.1, 408.0);
        assert!(o.0 > 500.0 && o.0 <= 640.0);
    }

    #[test]
    fn bottom_middle_centers() {
        let (r, o) = place(
            Some(&anchor(Edge::Bottom, 1280.0, 1428.0)),
            2560.0,
            1416.0,
            640.0,
            400.0,
            8.0,
        );
        assert_eq!(r.x, 960.0);
        assert_eq!(o.0, 320.0);
    }

    #[test]
    fn top_and_center() {
        let mut a = anchor(Edge::Top, 100.0, 10.0);
        a.reserved = [0.0, 30.0, 0.0, 0.0];
        let (r, o) = place(Some(&a), 2560.0, 1410.0, 640.0, 400.0, 8.0);
        assert_eq!(r.y, 8.0);
        assert_eq!(r.x, SIDE_MARGIN);
        assert_eq!(o.1, -8.0);
        let (r, _) = place(None, 1000.0, 800.0, 600.0, 400.0, 8.0);
        assert_eq!(r.x, 200.0);
    }

    #[test]
    fn tiny_screen_shrinks() {
        let (r, _) = place(None, 400.0, 300.0, 640.0, 500.0, 8.0);
        assert_eq!(r.w, 380.0);
        assert_eq!(r.h, 284.0);
    }

    #[test]
    fn every_edge() {
        // A 1000x800 surface inside reserved space: 40 left, 30 top.
        let at = |edge, x, y| {
            let mut a = anchor(edge, x, y);
            a.reserved = [40.0, 30.0, 0.0, 0.0];
            let (r, o) = place(Some(&a), 1000.0, 800.0, 200.0, 100.0, 8.0);
            ([r.x, r.y, r.w, r.h], o)
        };
        let size = |x, y| [x, y, 200.0, 100.0];
        assert_eq!(at(Edge::Top, 540.0, 0.0), (size(400.0, 8.0), (100.0, -8.0)));
        assert_eq!(
            at(Edge::Bottom, 540.0, 0.0),
            (size(400.0, 692.0), (100.0, 108.0))
        );
        assert_eq!(at(Edge::Left, 0.0, 430.0), (size(8.0, 350.0), (-8.0, 50.0)));
        assert_eq!(
            at(Edge::Right, 0.0, 430.0),
            (size(792.0, 350.0), (208.0, 50.0))
        );
        // Near the ends it stays on the screen and grows from the icon.
        assert_eq!(at(Edge::Left, 0.0, 40.0), (size(8.0, 8.0), (-8.0, 2.0)));
        assert_eq!(
            at(Edge::Right, 0.0, 825.0),
            (size(792.0, 692.0), (208.0, 100.0))
        );
        assert_eq!(at(Edge::Top, 45.0, 0.0), (size(10.0, 8.0), (0.0, -8.0)));
    }

    #[test]
    fn an_inset_bar_is_not_covered() {
        let at = |edge| {
            let mut a = anchor(edge, 500.0, 400.0);
            a.reserved = [0.0; 4];
            a.inset = 40.0;
            let (r, o) = place(Some(&a), 1000.0, 800.0, 200.0, 2000.0, 8.0);
            (r.x, r.y, r.w, r.h, o)
        };
        assert_eq!(at(Edge::Bottom), (400.0, 8.0, 200.0, 744.0, (100.0, 792.0)));
        assert_eq!(at(Edge::Top), (400.0, 48.0, 200.0, 744.0, (100.0, -48.0)));
        assert_eq!(at(Edge::Left), (48.0, 8.0, 200.0, 784.0, (-48.0, 392.0)));
        assert_eq!(at(Edge::Right), (752.0, 8.0, 200.0, 784.0, (248.0, 392.0)));
    }

    #[test]
    fn a_wide_panel_stays_on_the_screen() {
        for edge in [Edge::Left, Edge::Right] {
            let a = anchor(edge, 0.0, 0.0);
            let (r, _) = place(Some(&a), 400.0, 800.0, 900.0, 100.0, 24.0);
            assert!(r.x >= 0.0 && r.x + r.w <= 400.0, "{edge:?}: {r:?}");
        }
    }

    #[test]
    fn center_ignores_the_click() {
        let mut a = anchor(Edge::Right, 2000.0, 1000.0);
        a.center = true;
        a.inset = 40.0;
        let (r, o) = place(Some(&a), 1000.0, 800.0, 600.0, 400.0, 8.0);
        assert_eq!((r.x, r.y, r.w, r.h), (200.0, 170.0, 600.0, 400.0));
        assert_eq!(o, (300.0, 200.0));
    }

    #[test]
    fn a_rect_contains_its_points() {
        let r = Rect {
            x: 10.0,
            y: 20.0,
            w: 30.0,
            h: 40.0,
        };
        assert!(r.contains(10.0, 20.0) && r.contains(40.0, 60.0));
        for (x, y) in [(9.0, 30.0), (41.0, 30.0), (20.0, 19.0), (20.0, 61.0)] {
            assert!(!r.contains(x, y), "{x},{y}");
        }
    }
}
