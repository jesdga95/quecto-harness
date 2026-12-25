//! The embedded icons and the logo's strokes.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub(crate) const BRACES: &str = "logo/braces.svg";
pub(crate) const BRACES_BARE: &str = "logo/braces-bare.svg";

/// Serves the icons and logo. An application with assets of its own tries this
/// source first and falls through on `None`.
#[derive(Clone, Copy, Default)]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let bytes: Option<&'static [u8]> = match path {
            BRACES => Some(include_bytes!("../../../assets/logo-braces.svg")),
            BRACES_BARE => Some(include_bytes!("../../../assets/logo-braces-bare.svg")),
            _ => crate::Icon::ALL
                .iter()
                .find(|icon| icon.path() == path)
                .map(|icon| icon.svg()),
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}
