//! Cuts a drawing the model wrote to its last complete tag and strips it to an
//! allowlist. Nothing that can run, fetch or restyle survives.

use html5ever::tendril::TendrilSink;
use html5ever::{ParseOpts, ns, parse_document};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

use crate::markup::last_tag_end;

/// Counted as the browser counts a string, in UTF-16 units.
const LIMIT: usize = 256 * 1024;
/// Deeper nesting than any drawing needs, and shallow enough to walk.
const DEPTH: usize = 128;
const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

const ELEMENTS: &str = "svg g defs symbol use switch title desc style path rect circle ellipse line \
    polyline polygon text tspan textPath marker linearGradient radialGradient stop pattern clipPath \
    mask filter feBlend feColorMatrix feComponentTransfer feComposite feConvolveMatrix \
    feDiffuseLighting feDisplacementMap feDistantLight feDropShadow feFlood feFuncA feFuncB \
    feFuncG feFuncR feGaussianBlur feMerge feMergeNode feMorphology feOffset fePointLight \
    feSpecularLighting feSpotLight feTile feTurbulence";

/// A drawing that passed the allowlist, with the size its view box gives it.
pub(crate) struct Clean {
    /// Dropping the document empties its nodes, so it is kept with them.
    _dom: RcDom,
    root: Handle,
    pub width: f64,
    pub height: f64,
    view_box: String,
}

/// Whether `css` names a `url()` that is not a fragment of the drawing.
fn fetches(css: &str) -> bool {
    let lower = css.to_ascii_lowercase();
    lower
        .match_indices("url(")
        .any(|(i, _)| !lower[i + 4..].trim_start().starts_with('#'))
}

fn keeps(element: &str, name: &str, value: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("on") {
        false
    } else if lower == "href" || lower.ends_with(":href") {
        element == "use" && value.starts_with('#')
    } else if name == "style" {
        !fetches(value)
    } else {
        true
    }
}

fn find_svg(node: &Handle, depth: usize) -> Option<Handle> {
    if depth > DEPTH {
        return None;
    }
    if let NodeData::Element { name, .. } = &node.data
        && &*name.local == "svg"
    {
        return Some(node.clone());
    }
    node.children
        .borrow()
        .iter()
        .find_map(|child| find_svg(child, depth + 1))
}

fn attribute(node: &Handle, wanted: &str) -> Option<String> {
    let NodeData::Element { attrs, .. } = &node.data else {
        return None;
    };
    attrs
        .borrow()
        .iter()
        .find(|a| a.name.prefix.is_none() && &*a.name.local == wanted)
        .map(|a| a.value.to_string())
}

/// The leading number of a length such as `200px`.
fn number(text: &str) -> Option<f64> {
    let text = text.trim_start();
    let end = text
        .find(|c: char| !c.is_ascii_digit() && !"+-.eE".contains(c))
        .unwrap_or(text.len());
    (0..=end).rev().find_map(|i| text.get(..i)?.parse().ok())
}

/// `None` while there is nothing drawable.
pub(crate) fn clean(source: &str) -> Option<Clean> {
    if source.encode_utf16().count() > LIMIT {
        return None;
    }
    let markup = &source[..last_tag_end(source)];
    if markup.is_empty() {
        return None;
    }
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(markup);
    let root = find_svg(&dom.document, 0)?;
    let view_box = attribute(&root, "viewBox").or_else(|| {
        let width = number(&attribute(&root, "width")?)?;
        let height = number(&attribute(&root, "height")?)?;
        (width > 0.0 && height > 0.0).then(|| format!("0 0 {width} {height}"))
    })?;
    let parts: Vec<f64> = view_box
        .split([' ', ',', '\t', '\n', '\r'])
        .filter(|p| !p.is_empty())
        .map(|p| p.parse().unwrap_or(0.0))
        .collect();
    let (width, height) = (*parts.get(2)?, *parts.get(3)?);
    let sized = width > 0.0 && height > 0.0 && width.is_finite() && height.is_finite();
    sized.then(|| Clean {
        _dom: dom,
        root,
        width,
        height,
        view_box,
    })
}

/// Values the drawing takes from the page it sits in.
#[derive(Clone, Copy)]
pub(crate) struct Inherited<'a> {
    pub color: &'a str,
    pub font_family: &'a str,
}

fn name_ok(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || "_-.".contains(c))
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if c < ' ' || c == '\u{fffe}' || c == '\u{ffff}' => {}
            c => out.push(c),
        }
    }
}

fn push(name: &str, value: &str, out: &mut String) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    escape(value, out);
    out.push('"');
}

fn write(node: &Handle, depth: usize, out: &mut String) {
    let NodeData::Element { name, attrs, .. } = &node.data else {
        return;
    };
    let local: &str = &name.local;
    out.push('<');
    out.push_str(local);
    let mut written: Vec<String> = Vec::new();
    for attr in attrs.borrow().iter() {
        let prefix = attr.name.prefix.as_deref();
        let xlink = attr.name.ns == ns!(xlink) || prefix == Some("xlink");
        let full = match (xlink, &*attr.name.local) {
            (true, l) => format!("xlink:{l}"),
            (false, l) => l.to_string(),
        };
        let valid = name_ok(full.strip_prefix("xlink:").unwrap_or(&full));
        let skip = !valid
            || full == "xmlns"
            || (depth == 0 && ["width", "height", "style", "viewBox"].contains(&full.as_str()))
            || written.contains(&full)
            || !keeps(local, &full, &attr.value);
        if !skip {
            push(&full, &attr.value, out);
            written.push(full);
        }
    }
    out.push('>');
    for child in node.children.borrow().iter() {
        match &child.data {
            NodeData::Text { contents } => escape(&contents.borrow(), out),
            NodeData::Element { name, .. } if depth < DEPTH => {
                let tag: &str = &name.local;
                let style_fetches = tag == "style" && {
                    let css = text_of(child);
                    css.to_ascii_lowercase().contains("@import") || fetches(&css)
                };
                if *name.ns == *SVG_NS
                    && ELEMENTS.split_whitespace().any(|e| e == tag)
                    && !style_fetches
                {
                    write(child, depth + 1, out);
                }
            }
            _ => {}
        }
    }
    out.push_str("</");
    out.push_str(local);
    out.push('>');
}

fn text_of(node: &Handle) -> String {
    node.children
        .borrow()
        .iter()
        .filter_map(|child| match &child.data {
            NodeData::Text { contents } => Some(contents.borrow().to_string()),
            _ => None,
        })
        .collect()
}

impl Clean {
    /// A standalone SVG file of `width` by `height` pixels.
    pub(crate) fn svg(&self, width: u32, height: u32, inherited: Inherited) -> String {
        let mut body = String::new();
        write(&self.root, 0, &mut body);
        let has = |name| attribute(&self.root, name).is_some();
        let mut head = String::from("<svg");
        push("xmlns", SVG_NS, &mut head);
        push("xmlns:xlink", XLINK_NS, &mut head);
        push("width", &width.to_string(), &mut head);
        push("height", &height.to_string(), &mut head);
        push("viewBox", &self.view_box, &mut head);
        if !has("color") {
            push("color", inherited.color, &mut head);
        }
        if !has("font-family") {
            push("font-family", inherited.font_family, &mut head);
        }
        head + &body["<svg".len()..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: Inherited = Inherited {
        color: "#000",
        font_family: "Poppins",
    };

    fn svg(source: &str) -> String {
        clean(source).expect("drawable").svg(10, 10, INK)
    }

    #[test]
    fn nothing_that_runs_or_fetches_survives() {
        let out = svg(r##"<svg viewBox="0 0 1 1" onload="x()">
            <script>x()</script><foreignObject><p>hi</p></foreignObject>
            <image href="http://127.0.0.1/a"/><a href="#b"><rect/></a>
            <use href="#ok"/><use xlink:href="http://e/x.svg#y"/>
            <rect style="fill:url(http://e/)" onclick="x()"/><rect style="fill:url(#g)"/>
            <style>@import "x";</style><style>rect{fill:url( x.png )}</style>
            <style>rect{fill:red}</style><animate attributeName="x"/><feImage href="x"/></svg>"##);
        for gone in [
            "onload",
            "onclick",
            "script",
            "foreign",
            "image",
            "<a ",
            "e/x.svg",
            "http://e/",
            "@import",
            "x.png",
            "animate",
            "feImage",
            "127.0.0.1",
        ] {
            assert!(!out.contains(gone), "{gone} survived: {out}");
        }
        assert!(out.contains(r##"<use href="#ok">"##));
        assert!(out.contains("url(#g)") && out.contains("fill:red"));
    }

    #[test]
    fn a_prefix_draws_what_is_complete() {
        let out = svg(r#"<svg width="20" height="10"><rect width="1"/><circle r="#);
        assert!(out.contains(r#"viewBox="0 0 20 10""#));
        assert!(out.contains("<rect") && !out.contains("circle"));
        assert!(clean("<svg><rect/>").is_none());
        assert!(clean("<svg viewBox='0 0 0 5'>").is_none());
        assert!(clean("<sv").is_none());
    }

    #[test]
    fn hostile_nesting_and_size_are_refused() {
        let deep = format!("<svg viewBox='0 0 1 1'>{}", "<g>".repeat(20_000));
        assert!(svg(&deep).len() < 4096);
        assert!(clean(&format!("<svg viewBox='0 0 1 1'>{}", "a".repeat(LIMIT))).is_none());
    }
}
