//! LaTeX formulas as pictures (RaTeX, a Rust port of KaTeX; its fonts are built in).

use cairo::ImageSurface;
use dusk_core::Rgb;
use ratex_layout::{layout, to_display_list, LayoutOptions};
use ratex_types::color::Color;
use ratex_types::math_style::MathStyle;

/// Room around the ink, so nothing is cut off at the edges.
const PAD: f32 = 2.0;

#[derive(Clone, Debug)]
pub struct Formula {
    pub surf: ImageSurface,
    /// From the top of the picture to the line the text stands on.
    pub ascent: f64,
}

/// `px`: the size of the text around it. `display`: on lines of its own ($$ … $$).
pub fn formula(tex: &str, display: bool, px: f64, c: Rgb) -> Result<Formula, String> {
    let nodes = ratex_parser::parse(tex).map_err(|e| e.message)?;
    let (r, g, b) = c.f();
    let style = if display { MathStyle::Display } else { MathStyle::Text };
    let list = to_display_list(&layout(&nodes, &LayoutOptions::default().with_style(style).with_color(Color::new(r as f32, g as f32, b as f32, 1.0))));
    // KaTeX's letters are small for their size: 1.21 is its own correction
    let em = px * 1.21;
    let opts = ratex_render::RenderOptions { font_size: em as f32, padding: PAD, background_color: Color::new(0.0, 0.0, 0.0, 0.0), ..Default::default() };
    let png = ratex_render::render_to_png(&list, &opts)?;
    let surf = ImageSurface::create_from_png(&mut png.as_slice()).map_err(|e| e.to_string())?;
    Ok(Formula { surf, ascent: list.height * em + PAD as f64 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas() {
        let c = Rgb(255, 255, 255);
        let x = formula("x", false, 13.0, c).unwrap();
        let f = formula(r"\frac{a}{b}", true, 13.0, c).unwrap();
        assert!(f.surf.height() > x.surf.height() && f.ascent < f.surf.height() as f64);
        for ok in [r"\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}", r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}", r"\begin{aligned} a &= b \\ &= c \end{aligned}", r"\sum_{i=1}^{n} i", r"\vec{F} = m\vec{a}"] {
            assert!(formula(ok, true, 13.0, c).is_ok(), "{ok}");
        }
    }

    /// Half-typed formulas are shown as you type: an error, never a crash (release builds abort).
    #[test]
    fn half_typed() {
        let full = r"\left( \frac{\sqrt[3]{x_1^2}}{\text{é}} \right) \begin{cases} a & b \\ c \end{cases} \color{red}{y} \hspace{1em} \unknown";
        for (i, _) in full.char_indices() {
            let _ = formula(&full[..i], true, 13.0, Rgb(255, 255, 255));
            let _ = formula(&full[i..], false, 13.0, Rgb(255, 255, 255));
        }
    }
}
