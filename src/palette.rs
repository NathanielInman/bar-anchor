//! The drawers' colors, shared by every app so they look like one family.
//! Text keeps 4.5:1 and lamps and marks 3:1 against every background they sit
//! on; the tests hold them to it.
//!
//! GTK drawers get these as CSS tokens through `look` (the `gtk` feature);
//! a drawer drawn some other way (an egui tray) reads the constants.

pub type Rgb = (u8, u8, u8);

/// The panel, drawn at [`PANEL_ALPHA`] over whatever is behind it.
pub const PANEL: Rgb = (0x1e, 0x20, 0x24);
pub const PANEL_ALPHA: f64 = 0.96;
pub const BORDER: Rgb = (0x41, 0x46, 0x4e);
pub const TILE: Rgb = (0x2a, 0x2d, 0x32);
/// A hovered tile, the active tab, a selected row.
pub const TILE_HOVER: Rgb = (0x33, 0x37, 0x3d);
/// How much red a failed tile takes.
pub const FAILED_TINT: f64 = 0.10;
pub const MENU: Rgb = (0x1f, 0x22, 0x26);
/// Sunk into the panel: behind a log, a list, an entry.
pub const WELL: Rgb = (0x15, 0x17, 0x1a);
/// The empty part of a gauge or meter.
pub const TRACK: Rgb = (0x3a, 0x3e, 0x45);

pub const FG: Rgb = (0xc5, 0xc8, 0xc6);
/// Names and key hints: a step brighter than `FG`.
pub const BRIGHT: Rgb = (0xec, 0xee, 0xed);
pub const DIM: Rgb = (0x9e, 0xa6, 0xb2);
/// On a filled button, chip or bar.
pub const INK: Rgb = (0x1b, 0x1d, 0x20);

pub const ACCENT: Rgb = (0x88, 0xc0, 0xd0);
/// Good, done, healthy.
pub const GO: Rgb = (0xa3, 0xbe, 0x8c);
/// Heads up, busy, waiting.
pub const CAUTION: Rgb = (0xeb, 0xcb, 0x8b);
/// Failed, act now.
pub const STOP: Rgb = (0xea, 0x85, 0x8e);
pub const FROST: Rgb = (0x88, 0xc0, 0xd0);
pub const VIOLET: Rgb = (0xb4, 0x8e, 0xad);
pub const IDLE: Rgb = (0x8a, 0x91, 0x9c);
/// A key hint's letter sits on this.
pub const HINT: Rgb = (0x4b, 0x51, 0x5b);

/// Every token by its CSS name (`@ba_<name>`), for stylesheets and for
/// anything that recolors by name.
pub const TOKENS: [(&str, Rgb); 19] = [
    ("panel", PANEL),
    ("border", BORDER),
    ("tile", TILE),
    ("tile_hover", TILE_HOVER),
    ("menu", MENU),
    ("well", WELL),
    ("track", TRACK),
    ("fg", FG),
    ("bright", BRIGHT),
    ("dim", DIM),
    ("ink", INK),
    ("accent", ACCENT),
    ("go", GO),
    ("caution", CAUTION),
    ("stop", STOP),
    ("frost", FROST),
    ("violet", VIOLET),
    ("idle", IDLE),
    ("hint", HINT),
];

pub fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let m = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t).round() as u8;
    (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

/// 0..1 channels, for cairo and egui.
pub const fn unit(c: Rgb) -> (f64, f64, f64) {
    (c.0 as f64 / 255.0, c.1 as f64 / 255.0, c.2 as f64 / 255.0)
}

/// `#rrggbb`.
pub fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

/// The tokens as GTK `@define-color ba_<name>` lines. The panel carries its
/// alpha.
pub fn css_tokens() -> String {
    let mut s = String::new();
    for (name, c) in TOKENS {
        let value = if name == "panel" {
            format!("rgba({}, {}, {}, {PANEL_ALPHA})", c.0, c.1, c.2)
        } else {
            hex(c)
        };
        s.push_str(&format!("@define-color ba_{name} {value};\n"));
    }
    s
}

/// WCAG contrast, 1 to 21.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let lum = |c: Rgb| {
        let l = |v: u8| {
            let v = v as f64 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * l(c.0) + 0.7152 * l(c.1) + 0.0722 * l(c.2)
    };
    let (a, b) = (lum(a), lum(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything text and marks sit on.
    fn backgrounds() -> Vec<(&'static str, Rgb)> {
        // The panel shows a little of what is behind it: white at worst.
        let panel = mix((255, 255, 255), PANEL, PANEL_ALPHA);
        vec![
            ("panel", PANEL),
            ("panel over white", panel),
            ("tile", TILE),
            ("hover, active tab, selected row", TILE_HOVER),
            ("failed tile", mix(TILE, STOP, FAILED_TINT)),
            ("menu", MENU),
            ("well", WELL),
            ("caution strip", mix(panel, CAUTION, 0.07)),
            ("stop strip", mix(panel, STOP, 0.08)),
        ]
    }

    #[test]
    fn text_is_readable_on_everything() {
        for (on, bg) in backgrounds() {
            for (name, c) in [
                ("fg", FG),
                ("bright", BRIGHT),
                ("dim", DIM),
                ("go", GO),
                ("caution", CAUTION),
                ("stop", STOP),
                ("frost", FROST),
            ] {
                let r = contrast(c, bg);
                assert!(r >= 4.5, "{name} on {on}: {r:.2}");
            }
        }
        assert!(contrast(BRIGHT, HINT) >= 4.5);
        for fill in [STOP, FROST, GO, CAUTION, VIOLET, ACCENT] {
            assert!(contrast(INK, fill) >= 4.5);
        }
    }

    #[test]
    fn lamps_are_visible_on_everything() {
        for (on, bg) in backgrounds() {
            let dimmest_pulse = mix(bg, CAUTION, 0.55);
            for (name, c) in [
                ("idle", IDLE),
                ("go", GO),
                ("stop", STOP),
                ("frost", FROST),
                ("violet", VIOLET),
                ("pulse", dimmest_pulse),
            ] {
                let r = contrast(c, bg);
                assert!(r >= 3.0, "{name} on {on}: {r:.2}");
            }
        }
    }

    #[test]
    fn tokens_are_css() {
        let css = css_tokens();
        assert!(css.contains("@define-color ba_panel rgba(30, 32, 36, 0.96);"));
        assert!(css.contains("@define-color ba_stop #ea858e;"));
        assert_eq!(css.lines().count(), TOKENS.len());
    }

    #[test]
    fn contrast_is_wcag_s() {
        assert!((contrast((255, 255, 255), (0, 0, 0)) - 21.0).abs() < 0.01);
        assert!((contrast((0x77, 0x77, 0x77), (255, 255, 255)) - 4.48).abs() < 0.01);
    }
}
