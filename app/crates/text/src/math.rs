//! TeX laid out by RaTeX. A formula that cannot be laid out yields `None` and
//! is drawn as its source.

use ratex_layout::{LayoutOptions, layout, to_display_list};
use ratex_types::display_item::DisplayItem;
use ratex_types::math_style::MathStyle;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, OnceLock};

/// Longer sources are shown as text.
const MAX_SOURCE: usize = 4_000;
const MAX_EM: f64 = 2_000.0;

/// Drawing commands in em, with the baseline `height` below the top.
pub struct MathLayout {
    pub width: f32,
    pub height: f32,
    pub depth: f32,
    pub items: Vec<DisplayItem>,
}

type Cache = HashMap<(bool, String), Option<Arc<MathLayout>>>;

fn build(tex: &str, display: bool) -> Option<MathLayout> {
    let nodes = ratex_parser::parser::parse(tex).ok()?;
    let style = if display {
        MathStyle::Display
    } else {
        MathStyle::Text
    };
    let options = LayoutOptions {
        style,
        ..LayoutOptions::default()
    };
    let boxed = layout(&nodes, &options);
    ratex_layout::validate_layout(&boxed).ok()?;
    let list = to_display_list(&boxed);
    let size = [list.width, list.height, list.depth];
    if size.iter().any(|v| !v.is_finite() || v.abs() > MAX_EM) {
        return None;
    }
    Some(MathLayout {
        width: list.width as f32,
        height: list.height as f32,
        depth: list.depth as f32,
        items: list.items,
    })
}

/// Lays out a formula once. The same one arrives on every update of a stream.
pub fn math(tex: &str, display: bool) -> Option<Arc<MathLayout>> {
    if tex.len() > MAX_SOURCE {
        return None;
    }
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    let key = (display, tex.to_string());
    if let Ok(cache) = cache.lock()
        && let Some(found) = cache.get(&key)
    {
        return found.clone();
    }
    // A panic inside the layout crates costs this formula only.
    let built = catch_unwind(AssertUnwindSafe(|| build(tex, display)))
        .ok()
        .flatten()
        .map(Arc::new);
    if let Ok(mut cache) = cache.lock() {
        if cache.len() > 500 {
            cache.clear();
        }
        cache.insert(key, built.clone());
    }
    built
}
