//! The documents an artifact web view loads: a host page holding the model's
//! page in a sandboxed frame with no origin, under a policy that blocks every
//! request.

/// The largest page worth running. A larger one is shown as its source.
pub const PAGE_LIMIT: usize = 512 * 1024;

/// The host's policy. A `srcdoc` frame inherits it, so it allows everything
/// the page's own policy allows and nothing more.
const HOST_POLICY: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
                           img-src data:; font-src data:; form-action 'none'; base-uri 'none'";

const PAGE_POLICY: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
                           script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:\">";

// A clipped page draws only what fits the frame and never scrolls.
const CLIP: &str = "<style>html,body{overflow:hidden!important}</style>";

/// A video and nothing else, under a policy that lets only that video load.
pub(crate) fn video_document(mime: &str, base64: &str) -> String {
    format!(
        "<!doctype html><html><head><meta http-equiv=\"Content-Security-Policy\" \
         content=\"default-src 'none'; media-src data:; style-src 'unsafe-inline'; \
         form-action 'none'; base-uri 'none'\"><style>html,body{{margin:0;height:100%;\
         overflow:hidden;background:#000}}video{{width:100%;height:100%}}</style></head>\
         <body><video playsinline preload=\"auto\" \
         disablepictureinpicture \
         disableremoteplayback src=\"data:{mime};base64,{base64}\"></video></body></html>"
    )
}

/// Parses each copy of the source in an inert document, strips anything that
/// runs or fetches, and changes only the part of the body that differs, so what
/// is already drawn stays put as the page grows.
const SHELL_SCRIPT: &str = r##"
const DROP = "script,iframe,frame,frameset,object,embed,applet,base,meta,link,noscript,portal,template";
const URLS = ["href", "src", "srcset", "action", "formaction", "xlink:href", "poster", "background", "ping", "data", "srcdoc"];
function clean(root) {
  for (const el of root.querySelectorAll(DROP)) el.remove();
  for (const el of root.querySelectorAll("*")) {
    for (const attr of [...el.attributes]) {
      const name = attr.name.toLowerCase();
      const value = attr.value.trim();
      if (name.startsWith("on")) el.removeAttribute(attr.name);
      else if (URLS.includes(name)) {
        const keep = (name === "href" && value.startsWith("#")) ||
          (name === "src" && /^data:image\//i.test(value));
        if (!keep) el.removeAttribute(attr.name);
      }
    }
  }
}
function syncAttrs(to, from) {
  for (const attr of [...to.attributes]) if (!from.hasAttribute(attr.name)) to.removeAttribute(attr.name);
  for (const attr of [...from.attributes]) if (to.getAttribute(attr.name) !== attr.value) to.setAttribute(attr.name, attr.value);
}
function morph(to, from) {
  const a = to.childNodes, b = from.childNodes;
  let i = 0;
  while (i < a.length && i < b.length && a[i].isEqualNode(b[i])) i++;
  if (i === a.length - 1 && i === b.length - 1 && a[i].nodeType === 1 &&
      a[i].nodeName === b[i].nodeName && a[i].nodeName !== "STYLE") {
    syncAttrs(a[i], b[i]);
    morph(a[i], b[i]);
    return;
  }
  while (a.length > i) to.removeChild(to.lastChild);
  for (const node of [...b].slice(i)) to.appendChild(document.importNode(node, true));
}
const styles = document.createElement("style");
document.head.appendChild(styles);
addEventListener("message", (event) => {
  if (event.source !== parent || typeof event.data !== "string") return;
  const doc = new DOMParser().parseFromString(event.data, "text/html");
  clean(doc.documentElement);
  const css = [...doc.head.querySelectorAll("style")].map((s) => s.textContent).join("\n");
  if (styles.textContent !== css) styles.textContent = css;
  syncAttrs(document.body, doc.body);
  morph(document.body, doc.body);
});"##;

/// Holds the latest source until the shell has loaded, then passes it on.
const HOST_SCRIPT: &str = r#"
let latest = null, ready = false;
const frame = document.querySelector("iframe");
function send() { if (ready && latest !== null) frame.contentWindow.postMessage(latest, "*"); }
frame.addEventListener("load", () => { ready = true; send(); });
window.post = (markup) => { latest = markup; send(); };"#;

fn attribute(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;")
}

fn host(title: &str, inner: &str, script: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{HOST_POLICY}\">\
         <style>html,body{{margin:0;height:100%;overflow:hidden}}\
         iframe{{display:block;width:100%;height:100%;border:0}}</style></head><body>\
         <iframe title=\"{title}\" sandbox=\"allow-scripts\" referrerpolicy=\"no-referrer\" \
         srcdoc=\"{}\"></iframe>{script}</body></html>",
        attribute(inner)
    )
}

/// Drops a leading doctype, with the white space and comments before it.
fn without_doctype(source: &str) -> &str {
    let mut rest = source;
    loop {
        rest = rest.trim_start();
        match rest
            .strip_prefix("<!--")
            .and_then(|r| r.find("-->").map(|i| &r[i + 3..]))
        {
            Some(after) => rest = after,
            None => break,
        }
    }
    let is_doctype = rest
        .get(..9)
        .is_some_and(|s| s.eq_ignore_ascii_case("<!doctype"));
    match rest.find('>') {
        Some(end) if is_doctype => &rest[end + 1..],
        _ => source,
    }
}

/// The host of a finished page, whose scripts run.
pub(crate) fn run_document(source: &str, clip: bool) -> String {
    let clip = if clip { CLIP } else { "" };
    let page = format!(
        "<!doctype html>{PAGE_POLICY}{clip}{}",
        without_doctype(source)
    );
    host("Page", &page, "")
}

/// The host of a page still being written. Its shell's script is the only one
/// the shell's policy lets run.
pub(crate) fn live_document(nonce: &str) -> String {
    let shell = format!(
        "<!doctype html><html><head><meta http-equiv=\"Content-Security-Policy\" \
         content=\"default-src 'none'; script-src 'nonce-{nonce}'; style-src 'unsafe-inline'; \
         img-src data:; font-src data:\"><script nonce=\"{nonce}\">{SHELL_SCRIPT}</script>\
         </head><body></body></html>"
    );
    host(
        "Page, as it is written",
        &shell,
        &format!("<script>{HOST_SCRIPT}</script>"),
    )
}

/// The script that hands the live shell a new copy of the source.
pub(crate) fn post_script(markup: &str) -> String {
    format!("post({})", serde_json::Value::from(markup))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_cannot_close_the_frame_attribute() {
        let doc = run_document("\"></iframe><script>alert(1)</script>", false);
        assert_eq!(doc.matches("\"></iframe>").count(), 1);
        assert!(doc.contains("&quot;></iframe><script>"));
    }

    #[test]
    fn a_doctype_is_dropped() {
        assert_eq!(without_doctype("  <!-- a --> <!DOCTYPE html><p>"), "<p>");
        assert_eq!(without_doctype("<p><!doctype html>"), "<p><!doctype html>");
    }
}
