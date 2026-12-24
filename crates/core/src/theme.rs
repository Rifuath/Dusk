//! Catppuccin Mocha, with the background shades darkened by a factor.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const fn hex(v: u32) -> Self {
        Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }
    /// Multiply every channel by `1 - amount` (amount 0.3 = 30% darker).
    pub fn darken(self, amount: f64) -> Self {
        let k = (1.0 - amount).clamp(0.0, 1.0);
        let f = |c: u8| (c as f64 * k).round() as u8;
        Rgb(f(self.0), f(self.1), f(self.2))
    }
    /// "#rrggbb" (or "rrggbb").
    pub fn parse_hex(s: &str) -> Option<Rgb> {
        let h = s.trim().strip_prefix('#').unwrap_or(s.trim());
        if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(h, 16).ok().map(Rgb::hex)
    }
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
    pub fn f(self) -> (f64, f64, f64) {
        (self.0 as f64 / 255.0, self.1 as f64 / 255.0, self.2 as f64 / 255.0)
    }
    /// Blend towards `other` by `t` (0..1).
    pub fn mix(self, other: Rgb, t: f64) -> Rgb {
        let m = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * t).round() as u8;
        Rgb(m(self.0, other.0), m(self.1, other.1), m(self.2, other.2))
    }
}

#[derive(Clone, Debug)]
pub struct Palette {
    pub rosewater: Rgb,
    pub flamingo: Rgb,
    pub pink: Rgb,
    pub mauve: Rgb,
    pub red: Rgb,
    pub maroon: Rgb,
    pub peach: Rgb,
    pub yellow: Rgb,
    pub green: Rgb,
    pub teal: Rgb,
    pub sky: Rgb,
    pub sapphire: Rgb,
    pub blue: Rgb,
    pub lavender: Rgb,
    pub text: Rgb,
    pub subtext1: Rgb,
    pub subtext0: Rgb,
    pub overlay2: Rgb,
    pub overlay1: Rgb,
    pub overlay0: Rgb,
    pub surface2: Rgb,
    pub surface1: Rgb,
    pub surface0: Rgb,
    pub base: Rgb,
    pub mantle: Rgb,
    pub crust: Rgb,
    /// The highlight colour (focused workspace, selection, borders).
    pub accent: Rgb,
    /// 16 terminal colours (kitty colour0–15).
    pub ansi: [Rgb; 16],
    /// `stronger`: outlines in their full colour.
    pub strong: bool,
}

/// Built-in themes: (id, display name, default accent, default darken).
pub const THEMES: [(&str, &str, &str, f64); 2] = [
    ("manhattan", "Manhattan", "pink", 0.0),
    ("mocha", "Catppuccin Mocha", "mauve", 0.30),
];

/// Mocha colours that make sense as an accent, in display order.
pub const ACCENTS: [&str; 14] = [
    "rosewater", "flamingo", "pink", "mauve", "red", "maroon", "peach",
    "yellow", "green", "teal", "sky", "sapphire", "blue", "lavender",
];

impl Palette {
    /// Theme by id ("manhattan" or "mocha"); unknown ids fall back to Manhattan.
    pub fn theme(id: &str, darken: f64) -> Self {
        match id {
            "mocha" => Self::mocha(darken),
            _ => Self::manhattan(darken),
        }
    }

    /// Slate + mint/pink/lavender, after Archcraft's "Manhattan" look.
    pub fn manhattan(darken: f64) -> Self {
        let h = Rgb::hex;
        Palette {
            strong: false,
            rosewater: h(0xf3cbe0),
            flamingo: h(0xe8a6c9),
            pink: h(0xdb86ba),
            mauve: h(0xb4a1db),
            red: h(0xec7b83),
            maroon: h(0xd04e9d),
            peach: h(0xe49186),
            yellow: h(0xe7ce8b),
            green: h(0x74dd91),
            teal: h(0x9ee9ea),
            sky: h(0x75dbe1),
            sapphire: h(0x62cdcd),
            blue: h(0x7aa9e6),
            lavender: h(0xc3b5ea),
            text: h(0xf1fcf9),
            subtext1: h(0xe0e5e5),
            subtext0: h(0xc6d1d0),
            overlay2: h(0x9aa5a8),
            overlay1: h(0x7b8589),
            overlay0: h(0x5b6878),
            surface2: h(0x465463),
            surface1: h(0x353f4a),
            surface0: h(0x2a323b),
            base: h(0x20262c).darken(darken),
            mantle: h(0x1b2025).darken(darken),
            crust: h(0x15191e).darken(darken),
            accent: h(0xdb86ba),
            ansi: [
                h(0x465463), h(0xdb86ba), h(0x74dd91), h(0xe49186), h(0x75dbe1), h(0xb4a1db), h(0x9ee9ea), h(0xf1fcf9),
                h(0x5b6878), h(0xd04e9d), h(0x4bc66d), h(0xdb695b), h(0x3dbac2), h(0x825ece), h(0x62cdcd), h(0xe0e5e5),
            ],
        }
    }

    pub fn with_accent(mut self, name: &str) -> Self {
        if let Some((_, c)) = self.named().into_iter().find(|(n, _)| *n == name) {
            self.accent = c;
        } else if let Some(c) = Rgb::parse_hex(name) {
            self.accent = c;
        }
        self
    }

    /// Settings › Comfort › Stronger contrast: every quiet text one or two steps brighter, the edges
    /// of fields and popups clearly there.
    pub fn stronger(self) -> Self {
        Palette { overlay0: self.overlay2, overlay1: self.subtext0, overlay2: self.subtext1, subtext0: self.text, subtext1: self.text, strong: true, ..self }
    }

    /// Mocha with base/mantle/crust darkened by `darken` (0.3 = 30% darker).
    pub fn mocha(darken: f64) -> Self {
        Palette {
            strong: false,
            rosewater: Rgb::hex(0xf5e0dc),
            flamingo: Rgb::hex(0xf2cdcd),
            pink: Rgb::hex(0xf5c2e7),
            mauve: Rgb::hex(0xcba6f7),
            red: Rgb::hex(0xf38ba8),
            maroon: Rgb::hex(0xeba0ac),
            peach: Rgb::hex(0xfab387),
            yellow: Rgb::hex(0xf9e2af),
            green: Rgb::hex(0xa6e3a1),
            teal: Rgb::hex(0x94e2d5),
            sky: Rgb::hex(0x89dceb),
            sapphire: Rgb::hex(0x74c7ec),
            blue: Rgb::hex(0x89b4fa),
            lavender: Rgb::hex(0xb4befe),
            text: Rgb::hex(0xcdd6f4),
            subtext1: Rgb::hex(0xbac2de),
            subtext0: Rgb::hex(0xa6adc8),
            overlay2: Rgb::hex(0x9399b2),
            overlay1: Rgb::hex(0x7f849c),
            overlay0: Rgb::hex(0x6c7086),
            surface2: Rgb::hex(0x585b70),
            surface1: Rgb::hex(0x45475a),
            surface0: Rgb::hex(0x313244),
            base: Rgb::hex(0x1e1e2e).darken(darken),
            mantle: Rgb::hex(0x181825).darken(darken),
            crust: Rgb::hex(0x11111b).darken(darken),
            accent: Rgb::hex(0xcba6f7),
            ansi: [
                Rgb::hex(0x45475a), Rgb::hex(0xf38ba8), Rgb::hex(0xa6e3a1), Rgb::hex(0xf9e2af),
                Rgb::hex(0x89b4fa), Rgb::hex(0xf5c2e7), Rgb::hex(0x94e2d5), Rgb::hex(0xbac2de),
                Rgb::hex(0x585b70), Rgb::hex(0xf38ba8), Rgb::hex(0xa6e3a1), Rgb::hex(0xf9e2af),
                Rgb::hex(0x89b4fa), Rgb::hex(0xf5c2e7), Rgb::hex(0x94e2d5), Rgb::hex(0xa6adc8),
            ],
        }
    }

    /// Name → colour, for templates (`{{base}}`, `{{mauve}}` …).
    pub fn named(&self) -> Vec<(&'static str, Rgb)> {
        vec![
            ("rosewater", self.rosewater),
            ("flamingo", self.flamingo),
            ("pink", self.pink),
            ("mauve", self.mauve),
            ("red", self.red),
            ("maroon", self.maroon),
            ("peach", self.peach),
            ("yellow", self.yellow),
            ("green", self.green),
            ("teal", self.teal),
            ("sky", self.sky),
            ("sapphire", self.sapphire),
            ("blue", self.blue),
            ("lavender", self.lavender),
            ("text", self.text),
            ("subtext1", self.subtext1),
            ("subtext0", self.subtext0),
            ("overlay2", self.overlay2),
            ("overlay1", self.overlay1),
            ("overlay0", self.overlay0),
            ("surface2", self.surface2),
            ("surface1", self.surface1),
            ("surface0", self.surface0),
            ("base", self.base),
            ("mantle", self.mantle),
            ("crust", self.crust),
            ("accent", self.accent),
        ]
    }

    /// Replace every `{{name}}` with `#rrggbb` and `{{name_nohash}}` with `rrggbb`.
    pub fn render(&self, template: &str) -> String {
        let mut out = template.to_string();
        // ansi15 before ansi1 so the shorter key doesn't eat the longer one
        for i in (0..16).rev() {
            out = out.replace(&format!("{{{{ansi{i}}}}}"), &self.ansi[i].to_hex());
        }
        for (name, c) in self.named() {
            out = out.replace(&format!("{{{{{name}_nohash}}}}"), &c.to_hex()[1..]);
            out = out.replace(&format!("{{{{{name}}}}}"), &c.to_hex());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn darker_base() {
        let p = Palette::mocha(0.3);
        assert_eq!(p.base.to_hex(), "#151520");
        assert_eq!(Palette::manhattan(0.0).base.to_hex(), "#20262c");
        assert_eq!(p.mantle.to_hex(), "#11111a");
        assert_eq!(p.crust.to_hex(), "#0c0c13");
        assert_eq!(p.render("bg={{base}} x={{mauve_nohash}}"), "bg=#151520 x=cba6f7");
    }
}
