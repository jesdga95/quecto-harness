//! Paints a formula's glyphs, rules and paths.

use crate::math::MathLayout;
use gpui::{
    Bounds, Font, FontStyle, FontWeight, Hsla, PathBuilder, Pixels, Point, SharedString, TextRun,
    Window, fill, point, px, size,
};
use ratex_types::color::Color as Named;
use ratex_types::display_item::DisplayItem;
use ratex_types::path_command::PathCommand;

/// The face a RaTeX font name stands for, such as `Main-BoldItalic`.
fn face(name: &str) -> Font {
    let (family, variant) = name.split_once('-').unwrap_or((name, "Regular"));
    let mut font = gpui::font(SharedString::from(format!("KaTeX_{family}")));
    if variant.contains("Bold") {
        font.weight = FontWeight::BOLD;
    }
    if variant.contains("Italic") {
        font.style = FontStyle::Italic;
    }
    font
}

/// `origin` is the formula's left edge on its baseline.
pub fn paint(math: &MathLayout, origin: Point<Pixels>, em: f32, color: Hsla, window: &mut Window) {
    let top = origin.y - px(math.height * em);
    let place = |x: f64, y: f64| point(origin.x + px(x as f32 * em), top + px(y as f32 * em));
    // Black is what a formula that names no colour comes out as.
    let ink = |c: &Named| {
        if *c == Named::BLACK {
            color
        } else {
            Hsla::from(gpui::Rgba {
                r: c.r,
                g: c.g,
                b: c.b,
                a: c.a * color.a,
            })
        }
    };
    for item in &math.items {
        match item {
            DisplayItem::GlyphPath {
                x,
                y,
                scale,
                font,
                char_code,
                color: named,
                ..
            } => {
                let color = ink(named);
                let Some(c) = char::from_u32(*char_code) else {
                    continue;
                };
                let text = c.to_string();
                let font_size = px(em * *scale as f32);
                let run = TextRun {
                    len: text.len(),
                    font: face(font),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window
                    .text_system()
                    .shape_line(text.into(), font_size, &[run], None);
                let at = place(*x, *y);
                if gpui::RECORDS_PAINTED_TEXT {
                    let drawn = c.to_string();
                    window.record_painted_text_styled(&drawn, at, line.width, font_size, color);
                }
                for shaped in &line.runs {
                    for glyph in &shaped.glyphs {
                        let _ = window.paint_glyph(
                            point(at.x + glyph.position.x, at.y),
                            shaped.font_id,
                            glyph.id,
                            font_size,
                            color,
                        );
                    }
                }
            }
            DisplayItem::Line {
                x,
                y,
                width,
                thickness,
                dashed,
                color: named,
            } => {
                let color = ink(named);
                let t = px(*thickness as f32 * em).max(px(0.5));
                let at = place(*x, *y);
                let at = point(at.x, at.y - t / 2.0);
                let w = px(*width as f32 * em);
                if *dashed {
                    let mut from = px(0.0);
                    let mut left = 512;
                    while from < w && left > 0 {
                        let part = (t * 4.0).min(w - from);
                        window.paint_quad(fill(
                            Bounds::new(point(at.x + from, at.y), size(part, t)),
                            color,
                        ));
                        from += t * 8.0;
                        left -= 1;
                    }
                } else {
                    window.paint_quad(fill(Bounds::new(at, size(w, t)), color));
                }
            }
            DisplayItem::Rect {
                x,
                y,
                width,
                height,
                color: named,
            } => {
                let color = ink(named);
                let bounds = Bounds::new(
                    place(*x, *y),
                    size(px(*width as f32 * em), px(*height as f32 * em)),
                );
                window.paint_quad(fill(bounds, color));
            }
            DisplayItem::Path {
                x,
                y,
                commands,
                fill: filled,
                color: named,
            } => {
                let color = ink(named);
                // Each subpath is filled on its own, so parts wound opposite
                // ways do not cancel.
                let mut start = 0;
                for i in 1..=commands.len() {
                    if i < commands.len() && !matches!(commands[i], PathCommand::MoveTo { .. }) {
                        continue;
                    }
                    let mut path = if *filled {
                        PathBuilder::fill()
                    } else {
                        PathBuilder::stroke(px(em * 0.04))
                    };
                    let p = |a: f64, b: f64| place(x + a, y + b);
                    for command in &commands[start..i] {
                        match *command {
                            PathCommand::MoveTo { x, y } => path.move_to(p(x, y)),
                            PathCommand::LineTo { x, y } => path.line_to(p(x, y)),
                            PathCommand::CubicTo {
                                x1,
                                y1,
                                x2,
                                y2,
                                x,
                                y,
                            } => path.cubic_bezier_to(p(x, y), p(x1, y1), p(x2, y2)),
                            PathCommand::QuadTo { x1, y1, x, y } => {
                                path.curve_to(p(x, y), p(x1, y1))
                            }
                            PathCommand::Close => path.close(),
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color);
                    }
                    start = i;
                }
            }
        }
    }
}
