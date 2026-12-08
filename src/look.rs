//! The drawers' shared look: [`palette`](crate::palette) as CSS tokens, a base
//! stylesheet for what every drawer has (panel, tabs, tiles, rows, badges,
//! hints, footer, menus, scrollbars), the font, and the user's overrides.
//!
//! An app calls [`install`] once with its own stylesheet, which styles only
//! the app's own widgets and uses the `@ba_` tokens. Overrides load last:
//! `~/.config/bar-anchor/style.css` for every drawer, then
//! `~/.config/<app>/style.css` for one. Both reload when they change.

use gtk::gdk;
use gtk::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;

/// The base stylesheet, after the tokens.
pub const BASE_CSS: &str = include_str!("look.css");

thread_local! {
    static FONT: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
    static WATCHES: RefCell<Vec<gtk::gio::FileMonitor>> = const { RefCell::new(Vec::new()) };
}

/// Tokens and the base stylesheet, as one string.
pub fn base_css() -> String {
    crate::palette::css_tokens() + BASE_CSS
}

/// Where overrides for every drawer live.
pub fn shared_style_file() -> Option<PathBuf> {
    config_dir().map(|d| d.join("bar-anchor").join("style.css"))
}

fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

/// Styles the drawer: marks `window` as a drawer (`window.drawer` and
/// `window.<app>` in CSS) and loads the tokens, the base stylesheet,
/// `app_css`, then the overrides. `app_style_file` is the app's own override
/// file, if it has one (`~/.config/<app>/style.css` by convention).
pub fn install(
    window: &impl IsA<gtk::Window>,
    app: &str,
    app_css: &str,
    app_style_file: Option<PathBuf>,
) {
    let window: &gtk::Window = window.as_ref();
    window.add_css_class("drawer");
    window.add_css_class(app);
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let add = |css: &str, priority: u32| {
        let p = gtk::CssProvider::new();
        p.load_from_string(css);
        gtk::style_context_add_provider_for_display(&display, &p, priority);
    };
    add(&base_css(), gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    if !app_css.is_empty() {
        add(app_css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    }
    // Each override has its own provider, loaded now (empty when the file
    // is missing) and again whenever the file changes, so an edit shows
    // without restarting the drawer.
    let files: Vec<PathBuf> = [shared_style_file(), app_style_file]
        .into_iter()
        .flatten()
        .collect();
    let mut overrides = vec![];
    for (i, f) in files.iter().enumerate() {
        let p = gtk::CssProvider::new();
        load_override(&p, f);
        gtk::style_context_add_provider_for_display(
            &display,
            &p,
            gtk::STYLE_PROVIDER_PRIORITY_USER + i as u32,
        );
        overrides.push((p, f.clone()));
    }
    let monitors = crate::boot::watch_files(files, move || {
        for (p, f) in &overrides {
            load_override(p, f);
        }
    });
    WATCHES.with(|w| w.borrow_mut().extend(monitors));
}

fn load_override(p: &gtk::CssProvider, f: &std::path::Path) {
    match std::fs::read_to_string(f) {
        Ok(css) => p.load_from_string(&css),
        Err(_) => p.load_from_string(""),
    }
}

/// Sets the drawer's font family from an app setting; `None` leaves the
/// stylesheets' choice. Call it again to change it.
pub fn set_font(family: Option<&str>) {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    FONT.with(|slot| {
        let p = slot.borrow_mut().take().unwrap_or_else(|| {
            let p = gtk::CssProvider::new();
            gtk::style_context_add_provider_for_display(
                &display,
                &p,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
            );
            p
        });
        let css = match family.map(|f| f.replace(['"', '\\'], "")) {
            Some(f) if !f.trim().is_empty() => {
                format!(
                    "window.drawer {{ font-family: \"{}\", monospace; }}",
                    f.trim()
                )
            }
            _ => String::new(),
        };
        p.load_from_string(&css);
        *slot.borrow_mut() = Some(p);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_base_uses_only_tokens_it_defines() {
        let css = base_css();
        let defined: Vec<&str> = crate::palette::TOKENS.iter().map(|(n, _)| *n).collect();
        for word in css.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '@')) {
            if let Some(name) = word.strip_prefix("@ba_") {
                assert!(defined.contains(&name), "@ba_{name} is not a palette token");
            }
        }
    }

    #[test]
    fn overrides_live_under_config() {
        let f = shared_style_file().unwrap();
        assert!(f.ends_with("bar-anchor/style.css"));
    }
}
