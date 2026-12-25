//! The faces and colours text is set in. Colours are names until paint, so a
//! layout holds across a change of scheme or mode.

use gpui::{Font, FontStyle, FontWeight, Hsla, SharedString, px, rgb};
use text_highlight::Token;
use theme::Tokens;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Sans,
    Mono,
}

/// `size` is in pixels at the zoom the text is laid out for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub family: Family,
    pub strong: bool,
    pub italic: bool,
    pub tabular: bool,
    pub size: f32,
    pub line_height: f32,
    pub spacing: f32,
}

impl Face {
    pub fn sans(size: f32, factor: f32) -> Face {
        Face {
            family: Family::Sans,
            strong: false,
            italic: false,
            tabular: false,
            size,
            line_height: size * factor,
            spacing: 0.0,
        }
    }

    pub fn mono(size: f32, factor: f32) -> Face {
        Face {
            family: Family::Mono,
            ..Face::sans(size, factor)
        }
    }

    pub fn font(&self, mono: &SharedString) -> Font {
        let name: SharedString = match (self.family, self.strong, self.italic) {
            (Family::Mono, ..) => mono.clone(),
            (Family::Sans, false, false) => theme::SANS.into(),
            (Family::Sans, true, false) => theme::SANS_MEDIUM.into(),
            (Family::Sans, false, true) => "Poppins Oblique".into(),
            (Family::Sans, true, true) => "Poppins Medium Oblique".into(),
        };
        let mut font = gpui::font(name);
        match self.family {
            Family::Mono => {
                if self.strong {
                    font.weight = FontWeight::BOLD;
                }
                if self.italic {
                    font.style = FontStyle::Italic;
                }
            }
            Family::Sans => {
                if self.strong {
                    font.weight = FontWeight::MEDIUM;
                }
                if self.italic {
                    font.style = FontStyle::Italic;
                }
            }
        }
        if self.tabular {
            font.features = gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]));
        }
        if self.spacing != 0.0 {
            font = font.with_letter_spacing(px(self.spacing));
        }
        font
    }
}

/// A colour by its role.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink {
    Text,
    Text2,
    Muted,
    Mode,
    ModeBg,
    Crit,
    Hair,
    Border,
    Surface2,
    /// The browser's grey for a control that cannot be used.
    Disabled,
    /// The fill of a ticked box that cannot be changed.
    Ticked,
    Code(Token),
}

impl Ink {
    pub fn color(self, t: &Tokens) -> Hsla {
        match self {
            Ink::Disabled => gpui::hsla(0.0, 0.0, 118.0 / 255.0, 0.3),
            Ink::Ticked => gpui::hsla(0.0, 0.0, 0.5, 0.6),
            Ink::Text => t.text,
            Ink::Text2 => t.text_2,
            Ink::Muted => t.muted,
            Ink::Mode => t.mode,
            Ink::ModeBg => t.mode_bg,
            Ink::Crit => t.crit,
            Ink::Hair => t.hair,
            Ink::Border => t.border,
            Ink::Surface2 => t.surface_2,
            Ink::Code(token) => match token {
                Token::Keyword => t.hl_key,
                Token::Str => t.hl_str,
                Token::Number => t.hl_num,
                Token::Type => t.hl_type,
                Token::Function => t.hl_fn,
                Token::Comment => t.hl_com,
                Token::Addition => t.ok,
                Token::Deletion => t.crit,
            },
        }
    }
}

/// The background of selected text.
pub fn selection_color(dark: bool) -> Hsla {
    let mut c: Hsla = rgb(if dark { 0x3f638b } else { 0xb3d7ff }).into();
    c.a = 0.99;
    c
}
