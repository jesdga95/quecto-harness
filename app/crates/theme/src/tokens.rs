//! Every colour and shadow the interface draws, for both schemes and both modes.

use gpui::{Hsla, Rgba};

/// An opaque colour from `0xrrggbb`.
pub fn hex(value: u32) -> Hsla {
    rgba((value >> 16) as u8, (value >> 8) as u8, value as u8, 1.0)
}

/// The CSS `rgb(r g b / a)`.
pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> Hsla {
    Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a,
    }
    .into()
}

/// The CSS `color-mix(in srgb, <color> <share>, transparent)`.
pub fn fade(color: Hsla, share: f32) -> Hsla {
    Hsla {
        a: color.a * share,
        ..color
    }
}

/// One layer of a CSS `box-shadow`, in CSS pixels and with the CSS blur radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Hsla,
}

macro_rules! tokens {
    ($($field:ident = $name:literal),* $(,)?) => {
        /// The resolved custom properties. Fields carry the CSS names.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Tokens {
            $(pub $field: Hsla,)*
            pub shadow_composer: Shadow,
            pub shadow_toast: Shadow,
            pub shadow_popover: Shadow,
        }

        impl Tokens {
            /// Every colour token by its CSS name.
            pub const NAMES: &[&str] = &[$($name),*];

            pub fn get(&self, name: &str) -> Option<Hsla> {
                match name {
                    $($name => Some(self.$field),)*
                    _ => None,
                }
            }
        }
    };
}

tokens! {
    brand = "--brand", bg = "--bg", page = "--page", panel = "--panel", hair = "--hair",
    edge = "--edge", edge_focus = "--edge-focus", spin_run = "--spin-run", plan = "--plan",
    plan_bg = "--plan-bg", plan_edge = "--plan-edge", plan_edge_focus = "--plan-edge-focus",
    surface = "--surface", surface_2 = "--surface-2", card = "--card", card_edge = "--card-edge",
    head = "--head", border = "--border", border_2 = "--border-2", text = "--text",
    text_2 = "--text-2", muted = "--muted", accent = "--accent", accent_bg = "--accent-bg",
    ok = "--ok", ok_bg = "--ok-bg", warn = "--warn", warn_bg = "--warn-bg", crit = "--crit",
    crit_bg = "--crit-bg", btn = "--btn", btn_text = "--btn-text", hl_key = "--hl-key",
    hl_str = "--hl-str", hl_num = "--hl-num", hl_type = "--hl-type", hl_fn = "--hl-fn",
    hl_com = "--hl-com", term_bg = "--term-bg", term_ink = "--term-ink",
    term_prompt = "--term-prompt", term_muted = "--term-muted", term_bad = "--term-bad",
    term_edge = "--term-edge", c_system = "--c-system", c_agents = "--c-agents",
    c_tools = "--c-tools", c_msg = "--c-msg", glass = "--glass", glow_1 = "--glow-1",
    glow_2 = "--glow-2", glow_p1 = "--glow-p1", glow_p2 = "--glow-p2", mark = "--mark",
    brace = "--brace", mode = "--mode", mode_bg = "--mode-bg", mode_edge = "--mode-edge",
    mode_edge_focus = "--mode-edge-focus", mode_btn = "--mode-btn", mode_spin = "--mode-spin",
    mode_mark = "--mode-mark", mode_brace = "--mode-brace", mode_glow_1 = "--mode-glow-1",
    mode_glow_2 = "--mode-glow-2", wash = "--wash", wash_2 = "--wash-2", wash_3 = "--wash-3",
    wash_4 = "--wash-4", lift_1 = "--lift-1", lift_2 = "--lift-2", lift_3 = "--lift-3",
    veil = "--veil", scrim_1 = "--scrim-1", scrim_2 = "--scrim-2", scrim_3 = "--scrim-3",
    scrim_4 = "--scrim-4", scrim_5 = "--scrim-5", scrim_dialog = "--scrim-dialog",
    scrim_backdrop = "--scrim-backdrop", paper = "--paper", black = "--black",
    on_dark = "--on-dark", accent_ring = "--accent-ring", onboard_bg = "--onboard-bg",
    onboard_ink = "--onboard-ink", onboard_foot = "--onboard-foot",
}

impl Tokens {
    pub fn new(dark: bool, plan_mode: bool) -> Self {
        let pick = |light: Hsla, ink: Hsla| if dark { ink } else { light };
        let two = |light: u32, ink: u32| pick(hex(light), hex(ink));
        let slate = |a| rgba(100, 116, 139, a);
        let night = |a| rgba(15, 23, 42, a);
        let white = |a| rgba(255, 255, 255, a);
        let teal = |a| rgba(13, 148, 136, a);
        let mint = |a| rgba(45, 212, 191, a);
        let amber = |a| rgba(217, 119, 6, a);
        let gold = |a| rgba(252, 211, 77, a);

        let shadow = |y: f32, blur: f32, alpha: f32| Shadow {
            x: 0.0,
            y,
            blur,
            spread: 0.0,
            color: night(alpha),
        };

        let mut t = Self {
            brand: hex(0x0d9488),
            bg: two(0xf8fafc, 0x0f172a),
            page: two(0xffffff, 0x0f172a),
            panel: two(0xf7f9fb, 0x141d2e),
            hair: pick(night(0.07), rgba(226, 232, 240, 0.09)),
            edge: pick(teal(0.3), mint(0.28)),
            edge_focus: pick(teal(0.55), mint(0.5)),
            spin_run: two(0x0d9488, 0x2dd4bf),
            plan: two(0xb45309, 0xfcd34d),
            plan_bg: pick(hex(0xfdf0d5), gold(0.14)),
            plan_edge: pick(amber(0.5), gold(0.34)),
            plan_edge_focus: pick(amber(0.7), gold(0.58)),
            surface: two(0xffffff, 0x1a2436),
            surface_2: two(0xf1f5f9, 0x263145),
            card: two(0xf8fafc, 0x1d2739),
            card_edge: two(0xe2e8f0, 0x2e3b50),
            head: two(0xf9fbfc, 0x121a2b),
            border: two(0xe2e8f0, 0x2e3b50),
            border_2: two(0xcbd5e1, 0x475569),
            text: two(0x0f172a, 0xf1f5f9),
            text_2: two(0x475569, 0xcbd5e1),
            muted: two(0x64748b, 0x94a3b8),
            accent: two(0x0f766e, 0x2dd4bf),
            accent_bg: two(0xdff3f0, 0x10403c),
            ok: two(0x1a7f45, 0x48b878),
            ok_bg: two(0xe7f4ec, 0x123122),
            warn: two(0xb45309, 0xfcd34d),
            warn_bg: two(0xfef3c7, 0x3a2a0b),
            crit: two(0xb42318, 0xe97b70),
            crit_bg: two(0xfdeceb, 0x3a1f1c),
            btn: two(0x0f766e, 0x2dd4bf),
            btn_text: two(0xffffff, 0x0f172a),
            hl_key: two(0xbe123c, 0xfda4af),
            hl_str: two(0x0a7040, 0x86e0ac),
            hl_num: two(0xa35200, 0xf0c674),
            hl_type: two(0x1d4ed8, 0x93c5fd),
            hl_fn: two(0x0e7490, 0x67e8f9),
            hl_com: two(0x6b7a90, 0x8496ad),
            term_bg: two(0x15211d, 0x26382f),
            term_ink: hex(0xdfeae4),
            term_prompt: hex(0x63d6b4),
            term_muted: hex(0x8ca79c),
            term_bad: hex(0xf2a099),
            term_edge: rgba(223, 234, 228, 0.15),
            c_system: two(0x94a3b8, 0x64748b),
            c_agents: two(0xc2410c, 0xfb923c),
            c_tools: two(0x1d4ed8, 0x60a5fa),
            c_msg: two(0x0d9488, 0x2dd4bf),
            glass: pick(white(0.8), rgba(21, 30, 47, 0.74)),
            glow_1: pick(mint(0.24), mint(0.2)),
            glow_2: pick(teal(0.16), rgba(94, 234, 212, 0.16)),
            glow_p1: pick(amber(0.14), gold(0.18)),
            glow_p2: pick(gold(0.2), rgba(253, 230, 138, 0.1)),
            mark: two(0x0d9488, 0x2dd4bf),
            brace: two(0x0d9488, 0x2dd4bf),
            // The mode roles are filled below.
            mode: Hsla::default(),
            mode_bg: Hsla::default(),
            mode_edge: Hsla::default(),
            mode_edge_focus: Hsla::default(),
            mode_btn: Hsla::default(),
            mode_spin: Hsla::default(),
            mode_mark: Hsla::default(),
            mode_brace: Hsla::default(),
            mode_glow_1: Hsla::default(),
            mode_glow_2: Hsla::default(),
            wash: slate(0.12),
            wash_2: slate(0.16),
            wash_3: slate(0.18),
            wash_4: slate(0.1),
            lift_1: white(0.05),
            lift_2: white(0.08),
            lift_3: white(0.16),
            veil: white(0.55),
            scrim_1: night(0.28),
            scrim_2: night(0.35),
            scrim_3: night(0.6),
            scrim_4: night(0.62),
            scrim_5: night(0.82),
            scrim_dialog: night(0.42),
            scrim_backdrop: rgba(2, 6, 23, 0.55),
            paper: hex(0xffffff),
            black: hex(0x000000),
            on_dark: hex(0xffffff),
            accent_ring: teal(0.12),
            shadow_composer: shadow(1.0, 2.0, 0.04),
            shadow_toast: shadow(10.0, 30.0, 0.14),
            shadow_popover: shadow(14.0, 36.0, 0.18),
            onboard_bg: hex(0x0f2e2a),
            onboard_ink: hex(0x9fbfb9),
            onboard_foot: hex(0x7fa6a0),
        };

        if plan_mode {
            t.mode = t.plan;
            t.mode_bg = t.plan_bg;
            t.mode_edge = t.plan_edge;
            t.mode_edge_focus = t.plan_edge_focus;
            t.mode_btn = t.plan;
            t.mode_spin = t.plan;
            t.mode_mark = t.plan;
            t.mode_brace = t.plan;
            t.mode_glow_1 = t.glow_p1;
            t.mode_glow_2 = t.glow_p2;
            t.term_bg = two(0x231a0e, 0x33271a);
            t.term_ink = hex(0xf1e8d6);
            t.term_prompt = hex(0xf0b95a);
            t.term_muted = hex(0xb0a187);
            t.term_edge = rgba(241, 232, 214, 0.15);
        } else {
            t.mode = t.accent;
            t.mode_bg = t.accent_bg;
            t.mode_edge = t.edge;
            t.mode_edge_focus = t.edge_focus;
            t.mode_btn = t.btn;
            t.mode_spin = t.spin_run;
            t.mode_mark = t.mark;
            t.mode_brace = t.brace;
            t.mode_glow_1 = t.glow_1;
            t.mode_glow_2 = t.glow_2;
        }
        t
    }
}
