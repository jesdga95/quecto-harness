# Patches to GPUI 0.3.0

Metal is the only renderer that draws groups, gradients and blurs. On other renderers
`paint_group` draws its content unchanged and gradients are not drawn.

## 1. Text weight

`cx.text_system().set_coverage_gamma(Option<f32>)`. Some(1.8) by default on macOS: no stroke
dilation, and coverage is raised to the gamma. `None` draws as the published crate does.

Files: `gpui/src/text_system.rs`.

## 2. Browser rounding

`gpui::set_browser_rounding(bool)`, on by default. Layout keeps fractions (1/64 device
pixel) and each edge is snapped when painted. Line height is not rounded. Baselines follow
the browser: ascent, descent and half leading in whole CSS pixels, the baseline on a whole
device pixel. Borders between 0 and 1 device pixel are 1, others are floored.

`window.debug_bounds(..)` and element bounds are therefore fractional. Set the switch once,
before the first window opens.

Files: `gpui/src/{util,taffy,style,element,window}.rs`, `elements/text.rs`, `text_system/line.rs`.

## 3. Test records (`test-support`)

- `window.painted_text() -> Vec<(String, Point<Pixels>, Pixels)>`: one entry per painted
  visual line with its text, x origin, baseline as y, and width.
- `window.debug_bounds_all() -> Vec<(String, Bounds<Pixels>)>`.

Text painted glyph by glyph with `paint_glyph` is not recorded. Letter-spaced text painted
through `ShapedLine` or `WrappedLine` is.

Text is left out of `painted_text` when the content mask cuts off its baseline or its whole
width.

A space that overflows the wrap width hangs past the edge, as in CSS, so a line breaks only
when a word does not fit. Centred and right-aligned lines leave it out of their width.

`window.painted_text_styles()` gives the font size and starting colour of each entry. An
element that paints glyphs itself records its lines with `window.record_painted_text` or
`record_painted_text_styled`; both exist in every build and do nothing without the feature,
which `gpui::RECORDS_PAINTED_TEXT` reports.

## 4. Letter-spacing

```rust
div().letter_spacing(px(0.88)).child("PROJECTS")
let font = font.with_letter_spacing(px(0.88)); // for TextRun and shape_line
```

Also `TextStyle::letter_spacing` and `Font::letter_spacing()`. It is added after every
character, is part of shaping, wrapping and hit testing, and turns ligatures off.

## 5. Groups

Element styles:

```rust
div().group_opacity(0.6)                 // children do not show through each other
div().rounded(px(12.)).overflow_hidden().clip_rounded()
div().transform_translate(px(4.), px(0.)).transform_scale(1.05)
     .transform_scale_xy(1., 0.9).transform_rotate(Radians(0.1)).transform_origin(0.5, 1.)
div().fade_edges(Edges { top: px(24.), ..Default::default() })
```

Hitboxes follow translate, scale and rotate. A custom element that reads the mouse position
converts it with `window.local_point(&hitbox, event.position)`. `clip_rounded` alone does
not remove the rounded corners from hit testing.

For custom elements:

```rust
window.with_group_hit_test(bounds, &effects, |window| ..)   // in prepaint
window.paint_group(bounds, &effects, |window| ..)           // in paint
```

`GroupEffects` fields: `opacity, translate, scale, rotate, origin, clip, fade, blur,
backdrop_blur, backdrop_saturate, backdrop_radii, cache_key, smooth, animation`.

- `cache_key: Some(k)` keeps the rendered picture while `k` and its size stay the same.
  `k` must change whenever the content would look different.
- `smooth` keeps a picture without fine detail at a quarter of the resolution.
- `animation: Some(GroupAnimation::new(interval, |elapsed| GroupPose { .. }))` moves and
  fades the group without layout or paint. `interval` limits the frame rate only while
  nothing else asks for frames.

`HeadlessAppContext::capture_screenshot` poses groups and animated sprites for the time on
the test clock.

Cost: a rounded clip and nothing else is drawn in place. Opacity below 1, a transform, a
fade, a blur, a cache key or an animation renders the group into its own texture, one extra
render pass each frame. At most four rounded clips nest in place.

Group composites and gradients bind their state to buffer 2. Buffer 1 holds the depth scale
that every later quad reads.

## 6. Gradients

```rust
div().bg_gradient(Gradient::linear(90., [(0., a), (0.5, b), (1., c)]))  // CSS degrees
Gradient::radial(center, radii, stops)   // fractions of the box; radii (0.5, 0.5) is closest-side
Gradient::conic(center, from_degrees, stops).ring(px(1.6))
window.paint_gradient(bounds, corner_radii, &gradient)
```

Up to `MAX_GRADIENT_STOPS` (8) stops, mixed with premultiplied alpha.

## 7. Blur

```rust
div().blur(px(56.))                                        // CSS blur(56px)
div().backdrop_blur(px(22.)).backdrop_saturate(1.4)        // CSS backdrop-filter
```

The argument is the standard deviation, as in CSS `blur()`. A backdrop is blurred again
only when what is behind it changed. A path or surface anywhere in the frame disables that
reuse.

## 8. Frame times (`test-support` or `bench-support`)

`gpui::frame_timing::take() -> Vec<FrameTiming>`, finished frames oldest first, with
`cpu`, `gpu`, `to_gpu_end` (`Duration`) and `presented: Option<f64>` (seconds on the
display's media clock).

## 9. Outer shadows

As in CSS, a drop shadow (`.shadow(..)`, `window.paint_drop_shadows`) is cut out of the
box that casts it, rounded corners included, so a translucent box is not darkened by its
own shadow. No new API. Metal only.

Test: `an_outer_shadow_is_cut_out_of_its_box`.

## 10. SVG placement

With browser rounding on, `svg()` and `window.paint_svg` move the picture to a whole CSS
pixel, as a browser places an inline SVG. Its size is unchanged. No new API.

Test: `an_svg_is_painted_on_a_whole_css_pixel`.

## 11. Symbol fonts

A font the app registers with `add_fonts` loads even without an `m` glyph, so KaTeX's AMS,
Caligraphic, Script and Size fonts are usable by family name. System fonts still need one.
`em_width`, `em_advance`, `ch_width` and `ch_advance` return the font size for a font
without the glyph.

Test: `a_registered_font_without_an_m_loads`.

## 12. Baselines

`items_baseline` in flex and grid aligns first baselines, for `.child("text")`,
`StyledText` and custom elements that report one. A custom element calls
`window.report_baseline(y)` from its `request_measured_layout` measure function, `y`
measured from the top of its content box. `gpui::first_baseline(line_height, ascent,
descent)` gives where a browser puts the first line's baseline. An element that reports
none aligns by its bottom edge.

Files: `gpui/src/{window,taffy}.rs`, `elements/text.rs`, `text_system/line.rs`.

Test: `items_baseline_aligns_text_and_custom_elements`.

## 13. Key repeats

`KeystrokeEvent::is_held` is true when the platform sent the key down as a repeat, for
interceptors and observers. On macOS it is also kept for keys that an input method hands
back as a command. Keys replayed from a pending binding and keys forwarded from a native
view report false.

Files: `gpui/src/{app,window}.rs`, `gpui_platform_macos/src/window.rs`.

## 14. File drops after typing

A file drop counts as mouse input. Without it a window stays in keyboard modality while a
file is dragged in from another app, nothing counts as hovered and the drop is lost.

Files: `gpui/src/window.rs`.

## Tests

```sh
cargo test -p gpui
cargo test -p gpui_platform --features test-support,font-kit --test patches --test effects
```

Files of patches 5 to 8: `gpui/src/{effects,frame_timing,scene,window,style,styled}.rs`,
`elements/div.rs`, `gpui_platform_apple/src/{shaders.metal,metal_renderer.rs,metal_renderer/}`,
`gpui_platform_apple/build.rs`.
