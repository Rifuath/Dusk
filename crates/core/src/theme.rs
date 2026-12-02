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
    /// The highlight colour (focused workspace, selection, borders). Default: mauve.
    pub accent: Rgb,
}

/// Mocha colours that make sense as an accent, in display order.
pub const ACCENTS: [&str; 14] = [
    "rosewater", "flamingo", "pink", "mauve", "red", "maroon", "peach",
    "yellow", "green", "teal", "sky", "sapphire", "blue", "lavender",
];

impl Palette {
    pub fn with_accent(mut self, name: &str) -> Self {
        if let Some((_, c)) = self.named().into_iter().find(|(n, _)| *n == name) {
            self.accent = c;
        }
        self
    }

    /// Mocha with base/mantle/crust darkened by `darken` (0.3 = 30% darker).
    pub fn mocha(darken: f64) -> Self {
        Palette {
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
        assert_eq!(p.mantle.to_hex(), "#11111a");
        assert_eq!(p.crust.to_hex(), "#0c0c13");
        assert_eq!(p.render("bg={{base}} x={{mauve_nohash}}"), "bg=#151520 x=cba6f7");
    }
}
