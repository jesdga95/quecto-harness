//! read_image: a picture from the project, sent to the model as it is.

use crate::args::decode;
use crate::{MAX_IMAGE, Outcome, Runner, sniff};
use gostd::op_error;
use std::fs::{self, File};
use std::io::Read;

args! {
    pub struct ReadImageArgs("tools.ReadImageArgs") {
        pub path: String => "path",
    }
}

/// A picture a result carries beside its text. `abs` is where it was found; the
/// caller copies it from there before the next request. A picture that arrived
/// as bytes, from an MCP server, has data and no `abs`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Image {
    pub abs: String,
    pub path: String,
    pub mime: String,
    pub bytes: usize,
    pub data: Vec<u8>,
}

impl Runner {
    /// The type is told from the bytes, so a name ending in .png proves nothing.
    pub fn read_image(&self, raw: &str) -> Result<Outcome, String> {
        let ReadImageArgs { path: arg } = decode("read_image", raw)?;
        if arg.is_empty() {
            return Err("read_image needs a path".to_owned());
        }
        let path = self.resolve_read(&arg)?;
        let info = fs::metadata(&path).map_err(|_| format!("{arg}: no such file"))?;
        if info.is_dir() {
            return Err(format!("{arg} is a directory"));
        }
        if info.len() == 0 {
            return Err(format!("{arg} is empty"));
        }
        if info.len() > MAX_IMAGE {
            return Err(format!(
                "{arg} is {} MB, the limit is {} MB",
                info.len() >> 20,
                MAX_IMAGE >> 20
            ));
        }
        let file = File::open(&path)
            .map_err(|_| format!("open {arg}: check the permissions on the file"))?;
        let mut head = Vec::new();
        file.take(512)
            .read_to_end(&mut head)
            .map_err(|e| format!("read {arg}: {}", op_error("read", &path, &e)))?;
        let mime = sniff::mime(&head);
        let Some(name) = sniff::image_name(mime) else {
            return Err(format!(
                "{arg} is not a PNG, JPEG, GIF or WebP image: use read for a text file"
            ));
        };
        let rel = self.rel(&path);
        let bytes = info.len() as usize;
        Ok(Outcome {
            output: format!("{rel}, {name}, {}.", size_label(bytes)),
            bytes,
            image: Some(Image {
                abs: path,
                path: rel,
                mime: mime.to_owned(),
                bytes,
                data: Vec::new(),
            }),
            ..Outcome::default()
        })
    }
}

/// A file size in the unit that keeps it short.
fn size_label(n: usize) -> String {
    if n < 1 << 20 {
        format!("{} KB", n.div_ceil(1024))
    } else {
        format!("{:.1} MB", n as f64 / f64::from(1 << 20))
    }
}
