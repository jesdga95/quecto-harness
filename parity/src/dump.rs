//! The layout written beside every picture. The reference fills all of it; a
//! GPUI capture fills the marks and lines.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Dump {
    pub fixture: String,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    /// Named elements, `[x, y, width, height]` in logical pixels.
    pub marks: Vec<Mark>,
    /// Painted boxes, used to find flat colours, borders, corners and soft paint.
    pub elements: Vec<Element>,
    /// Visible text, one entry per painted segment of a visual line.
    pub lines: Vec<Line>,
    /// False when the capture had no way to read painted text.
    #[serde(default = "yes")]
    pub has_lines: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Mark {
    pub name: String,
    #[serde(rename = "box")]
    pub rect: [f32; 4],
    /// Under a modal dialog. A comparison of parts leaves these out.
    pub behind: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Element {
    pub tag: String,
    #[serde(rename = "box")]
    pub rect: [f32; 4],
    pub bg: bool,
    /// Top, right, bottom, left widths; zero where the side is not painted.
    pub border: [f32; 4],
    pub radius: f32,
    /// How far this element's glow, blur or shadow reaches; zero for none.
    pub soft: f32,
    /// Under a modal dialog. A comparison of parts leaves these out.
    pub behind: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Line {
    pub text: String,
    pub x: f32,
    pub w: f32,
    /// The baseline's distance from the top of the window.
    pub base: f32,
    /// Font size, used for the ink box; 14 where the capture does not say.
    pub size: f32,
    pub style: String,
    /// The text was cut off by an ellipsis.
    pub trunc: bool,
    /// Under a modal dialog. A comparison of parts leaves these out.
    pub behind: bool,
}

impl Dump {
    pub fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("read {}: Capture it first", path.display()))?;
        let mut dump: Dump =
            serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        for line in &mut dump.lines {
            if line.size == 0.0 {
                line.size = line
                    .style
                    .split("px")
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(14.0);
            }
        }
        Ok(dump)
    }
}
