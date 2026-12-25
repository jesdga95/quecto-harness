//! The window's size, place, display and mode, kept in the state folder.

use std::path::Path;

use gpui::{App, Bounds, DisplayId, Pixels, Window, WindowBounds, point, px, size};

const FILE: &str = "window.json";
const DEFAULT: (f32, f32) = (1280.0, 860.0);
pub const MIN: (f32, f32) = (520.0, 480.0);

#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub bounds: [f32; 4],
    pub mode: &'static str,
    /// The display's lasting name, empty when it has none.
    pub display: String,
}

impl Placement {
    pub fn of(window: &Window, cx: &App) -> Self {
        let (mode, bounds) = match window.window_bounds() {
            WindowBounds::Windowed(b) => ("windowed", b),
            WindowBounds::Maximized(b) => ("maximized", b),
            WindowBounds::Fullscreen(b) => ("fullscreen", b),
        };
        let display = window
            .display(cx)
            .and_then(|d| d.uuid().ok())
            .map(|u| u.to_string())
            .unwrap_or_default();
        let Bounds { origin, size } = bounds;
        Self {
            bounds: [origin.x, origin.y, size.width, size.height].map(f32::from),
            mode,
            display,
        }
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        let mut bounds = [0.0; 4];
        for (i, out) in bounds.iter_mut().enumerate() {
            *out = v["bounds"][i].as_f64()? as f32;
        }
        let mode = match v["mode"].as_str() {
            Some("maximized") => "maximized",
            Some("fullscreen") => "fullscreen",
            _ => "windowed",
        };
        Some(Self {
            bounds,
            mode,
            display: v["display"].as_str().unwrap_or_default().into(),
        })
    }

    pub fn load(home: &Path) -> Option<Self> {
        Self::parse(&std::fs::read(home.join(FILE)).ok()?)
    }

    pub fn save(&self, home: &Path) {
        let body = serde_json::json!({
            "bounds": self.bounds, "mode": self.mode, "display": self.display,
        });
        let written = std::fs::create_dir_all(home)
            .and_then(|_| std::fs::write(home.join(FILE), body.to_string()));
        if let Err(e) = written {
            eprintln!(
                "Could not save the window's place in {}: {e}",
                home.display()
            );
        }
    }
}

/// Where to open: the saved place on its display, or centred when there is
/// none, its display is gone, or it would be out of reach.
pub fn restore(saved: Option<&Placement>, cx: &App) -> (WindowBounds, Option<DisplayId>) {
    let centred = |w: f32, h: f32| Bounds::centered(None, size(px(w), px(h)), cx);
    let Some(saved) = saved else {
        return (WindowBounds::Windowed(centred(DEFAULT.0, DEFAULT.1)), None);
    };
    let [x, y, w, h] = saved.bounds;
    let (w, h) = (w.max(MIN.0), h.max(MIN.1));
    let display = cx
        .displays()
        .into_iter()
        .find(|d| d.uuid().is_ok_and(|u| u.to_string() == saved.display));
    let bounds: Bounds<Pixels> = match &display {
        Some(d) if reachable([x, y, w, h], dimensions(d.bounds())) => {
            Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
        }
        _ => centred(w, h),
    };
    let bounds = match saved.mode {
        "maximized" => WindowBounds::Maximized(bounds),
        "fullscreen" => WindowBounds::Fullscreen(bounds),
        _ => WindowBounds::Windowed(bounds),
    };
    (bounds, display.map(|d| d.id()))
}

fn dimensions(screen: Bounds<Pixels>) -> (f32, f32) {
    (screen.size.width.into(), screen.size.height.into())
}

/// Whether enough of the title bar is on a screen of this size to drag it.
fn reachable([x, y, w, _]: [f32; 4], screen: (f32, f32)) -> bool {
    x + w >= 100.0 && x <= screen.0 - 100.0 && y >= -40.0 && y <= screen.1 - 40.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_placement_survives_the_file() {
        let home = std::env::temp_dir().join(format!("quecto-place-{}", std::process::id()));
        let place = Placement {
            bounds: [10.0, 40.0, 900.0, 600.0],
            mode: "maximized",
            display: "a".into(),
        };
        place.save(&home);
        assert_eq!(Placement::load(&home), Some(place));
        std::fs::remove_dir_all(&home).unwrap();
        assert_eq!(Placement::parse(b"{\"bounds\":[1]}"), None);
    }

    #[test]
    fn a_window_left_off_screen_is_not_reachable() {
        assert!(reachable([0.0, 30.0, 900.0, 600.0], (1512.0, 982.0)));
        assert!(!reachable([3000.0, 30.0, 900.0, 600.0], (1512.0, 982.0)));
    }
}
