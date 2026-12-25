//! Lays out each markdown file of a folder and writes its height and lines as
//! JSON, for comparison with a browser.

use gpui::{AssetSource, HeadlessAppContext, SharedString};
use std::borrow::Cow;
use std::sync::Arc;
use text::{Params, Variant};

struct NoAssets;

impl AssetSource for NoAssets {
    fn load(&self, _: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(None)
    }
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(from), Some(to)) = (args.next(), args.next()) else {
        eprintln!("Give an input folder and an output folder.");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&to).expect("create output folder");
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(NoAssets),
        || Ok(None),
    );
    cx.update(|cx| {
        theme::init(cx).expect("theme");
        text::init(cx).expect("fonts");
    });
    let system = cx.update(|cx| cx.text_system().clone());
    let mut files: Vec<_> = std::fs::read_dir(from)
        .expect("read folder")
        .map(|e| e.expect("entry").path())
        .collect();
    files.sort();
    for path in files {
        let source = std::fs::read_to_string(&path).expect("read file");
        let params = Params {
            width: 772.0,
            zoom: 1.0,
            mono: "Menlo".into(),
            variant: Variant::Reply,
        };
        let layout = text::prepare(&system, &source, true, params, None);
        let lines: Vec<_> = layout
            .visual_lines()
            .into_iter()
            .map(|l| serde_json::json!({"text": l.text, "left": l.left, "right": l.right, "mid": l.middle}))
            .collect();
        let name = path
            .file_stem()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        let out = serde_json::json!({"height": layout.height, "lines": lines});
        std::fs::write(format!("{to}/{name}.json"), out.to_string()).expect("write");
    }
}
