//! The sidebar's shortcuts, as GPUI keystroke strings and as labels.

pub struct Shortcut {
    pub keystroke: &'static str,
    pub label: &'static str,
}

const MAC: bool = cfg!(target_os = "macos");

pub const NEW_SESSION: Shortcut = Shortcut {
    keystroke: if MAC { "cmd-n" } else { "alt-n" },
    label: if MAC { "\u{2318}N" } else { "Alt+N" },
};
pub const ROUTINES: Shortcut = Shortcut {
    keystroke: if MAC { "cmd-r" } else { "alt-r" },
    label: if MAC { "\u{2318}R" } else { "Alt+R" },
};
pub const SEARCH: Shortcut = Shortcut {
    keystroke: if MAC { "cmd-k" } else { "ctrl-k" },
    label: if MAC { "\u{2318}K" } else { "Ctrl+K" },
};
