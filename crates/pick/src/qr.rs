//! Wi-Fi QR codes ("WIFI:T:WPA;S:name;P:password;;"), which phone cameras offer to join.

use dusk_core::x::{self, fill_rounded};
use dusk_core::Rgb;
use qrcode::{Color, EcLevel, QrCode};

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | ';' | ',' | ':' | '"') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// The text to encode; `password` None = open network.
pub fn wifi_payload(ssid: &str, password: Option<&str>) -> String {
    match password {
        Some(p) => format!("WIFI:T:WPA;S:{};P:{};;", esc(ssid), esc(p)),
        None => format!("WIFI:T:nopass;S:{};;", esc(ssid)),
    }
}

/// Draw the code as a white card of `size` px at (x, y); modules snap to whole pixels.
pub fn draw(cr: &cairo::Context, data: &str, x: f64, y: f64, size: f64) -> Result<(), cairo::Error> {
    let Ok(code) = QrCode::with_error_correction_level(data.as_bytes(), EcLevel::M) else { return Ok(()) };
    let n = code.width();
    let colors = code.to_colors();
    fill_rounded(cr, x, y, size, size, 12.0, Rgb(255, 255, 255));
    // 2-module quiet zone on each side (the white card adds a bit more)
    let m = (size / (n + 4) as f64).floor().max(1.0);
    let ox = (x + (size - m * n as f64) / 2.0).round();
    let oy = (y + (size - m * n as f64) / 2.0).round();
    x::set(cr, Rgb(0, 0, 0));
    for (i, c) in colors.iter().enumerate() {
        if *c == Color::Dark {
            cr.rectangle(ox + (i % n) as f64 * m, oy + (i / n) as f64 * m, m, m);
        }
    }
    cr.fill()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_escapes_specials() {
        assert_eq!(wifi_payload("Home", Some("pa;ss")), "WIFI:T:WPA;S:Home;P:pa\\;ss;;");
        assert_eq!(wifi_payload("a:b", None), "WIFI:T:nopass;S:a\\:b;;");
    }
}
