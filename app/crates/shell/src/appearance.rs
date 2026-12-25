//! The scheme choice and zoom, kept in the state folder, and the system's
//! reduced motion setting.

use std::path::Path;

use gpui::App;
use theme::{ActiveTheme, SchemePref};

const FILE: &str = "desktop.json";
/// Where the page keeps its own choice of scheme, which stands over the one in [`FILE`].
const PAGE: &str = "app.json";
/// One zoom step: half a level of a factor of 1.2.
const STEP: f32 = 1.095_445_1;

fn read(path: &Path) -> serde_json::Value {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn scheme<'a>(page: &'a serde_json::Value, stored: &'a serde_json::Value) -> Option<&'a str> {
    page["theme"].as_str().or(stored["theme"].as_str())
}

pub fn load(home: &Path, cx: &mut App) {
    let (page, stored) = (read(&home.join(PAGE)), read(&home.join(FILE)));
    if let Some(name) = scheme(&page, &stored) {
        theme::set_pref(cx, SchemePref::from_name(name));
    }
    if let Some(zoom) = stored["zoom"].as_f64() {
        theme::set_zoom(cx, zoom as f32);
    }
}

pub fn save(home: &Path, cx: &App) {
    let theme = cx.theme();
    let body = serde_json::json!({ "theme": theme.pref().name(), "zoom": theme.zoom() });
    let written = std::fs::create_dir_all(home)
        .and_then(|_| std::fs::write(home.join(FILE), body.to_string()));
    if let Err(e) = written {
        eprintln!("Could not save the appearance in {}: {e}", home.display());
    }
}

/// The zoom one step in or out of `zoom`, landing exactly on 1.
pub fn stepped(zoom: f32, steps: i32) -> f32 {
    let level = (zoom.ln() / STEP.ln()).round() as i32 + steps;
    if level == 0 { 1.0 } else { STEP.powi(level) }
}

/// Follows the system's "reduce motion" setting.
pub fn read_reduce_motion(cx: &mut App) {
    let on = objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    cx.set_reduce_motion(on);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_decides_the_scheme() {
        let (dark, light) = (
            serde_json::json!({"theme": "dark"}),
            serde_json::json!({"theme": "light"}),
        );
        assert_eq!(scheme(&dark, &light), Some("dark"));
        assert_eq!(scheme(&serde_json::Value::Null, &light), Some("light"));
    }

    #[test]
    fn zoom_steps_return_to_one() {
        assert_eq!(stepped(stepped(1.0, 1), -1), 1.0);
        assert!((stepped(stepped(1.0, 1), 1) - 1.2).abs() < 0.001);
    }
}
