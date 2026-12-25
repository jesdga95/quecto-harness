//! `parity-compare [--ref DIR] [--candidate DIR] [--report DIR] [name or prefix* ...]`
//! Exits with 1 if any fixture fails or has no capture.

use std::path::PathBuf;

use anyhow::{Context, Result};

fn main() -> Result<()> {
    let out = parity::out();
    let (mut reference, mut candidate, mut target) =
        (out.join("ref"), out.join("gpui"), out.join("report"));
    let mut wanted = vec![];
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .map(PathBuf::from)
                .context("A folder must follow the option")
        };
        match arg.as_str() {
            "--ref" => reference = value()?,
            "--candidate" => candidate = value()?,
            "--report" => target = value()?,
            _ => wanted.push(arg),
        }
    }
    if !parity::compare::folders(&reference, &candidate, &target, &wanted)? {
        std::process::exit(1);
    }
    Ok(())
}
