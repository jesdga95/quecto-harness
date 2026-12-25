//! Compares a GPUI capture with the reference capture of the same fixture.
//! With the `capture` feature it also takes the GPUI capture.

#[cfg(feature = "capture")]
pub mod capture;
pub mod compare;
pub mod dump;
#[cfg(feature = "screen")]
mod machine;
pub mod report;
#[cfg(feature = "screen")]
mod run;
#[cfg(feature = "screen")]
pub mod screen;
#[cfg(feature = "screen")]
pub mod scroll;
#[cfg(feature = "capture")]
mod slot;

#[cfg(feature = "screen")]
pub use run::main;

/// Whether a name is picked by a list of names and `prefix*` patterns. An
/// empty list picks all.
pub fn named(wanted: &[String], name: &str) -> bool {
    wanted.is_empty()
        || wanted.iter().any(|w| {
            w.strip_suffix('*')
                .map_or(w == name, |p| name.starts_with(p))
        })
}

/// The folder captures and reports are written under.
pub fn out() -> std::path::PathBuf {
    std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/out"))
}
