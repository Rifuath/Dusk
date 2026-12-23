//! The moon and the Earth for the clock panel: where the sun and the moon are (short formulas,
//! right to about an hour), and drawing them. Times are days since noon on 1 January 2000, UTC.

use dusk_core::x;
use dusk_core::{Palette, Rgb};
use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

fn sin(deg: f64) -> f64 {
    deg.to_radians().sin()
}
fn cos(deg: f64) -> f64 {
    deg.to_radians().cos()
}

/// Seconds since 1970 as days since 2000.
pub fn days(unix: i64) -> f64 {
    (unix - 946_728_000) as f64 / 86400.0
}
pub fn unix(t: f64) -> i64 {
    (t * 86400.0).round() as i64 + 946_728_000
}

// ---------------------------------------------------------------- where they are

/// How far the moon has gone round from the sun, in degrees: 0 new, 180 full. (Meeus,
/// Astronomical Algorithms, chapter 48.)
pub fn elongation(t: f64) -> f64 {
    let c = t / 36525.0;
    let d = 297.8501921 + 445267.1114034 * c;
    let sun = 357.5291092 + 35999.0502909 * c;
    let moon = 134.9633964 + 477198.8675055 * c;
    (d + 6.289 * sin(moon) - 2.1 * sin(sun) + 1.274 * sin(2.0 * d - moon) + 0.658 * sin(2.0 * d) + 0.214 * sin(2.0 * moon) + 0.11 * sin(d)).rem_euclid(360.0)
}

/// How much of the moon is lit, 0 to 1.
pub fn lit(e: f64) -> f64 {
    (1.0 - cos(e)) / 2.0
}

/// When the moon is next at `target` (0 new, 180 full).
pub fn next(t: f64, target: f64) -> f64 {
    const PER_DAY: f64 = 12.1907;
    let mut at = t + (target - elongation(t)).rem_euclid(360.0) / PER_DAY;
    for _ in 0..8 {
        at += ((target - elongation(at) + 180.0).rem_euclid(360.0) - 180.0) / PER_DAY;
    }
    at
}

pub fn phase_name(e: f64) -> &'static str {
    let names = [
        (6.0, "New moon"), (38.0, "Thin crescent"), (83.0, "Crescent"), (97.0, "Half moon"), (160.0, "Growing"), (174.0, "Almost full"), (186.0, "Full moon"),
        (200.0, "Just past full"), (263.0, "Shrinking"), (277.0, "Half moon"), (322.0, "Crescent"), (354.0, "Thin crescent"),
    ];
    names.iter().find(|(to, _)| e < *to).map_or("New moon", |(_, n)| n)
}

/// The place on Earth with the sun straight above it: latitude, longitude.
pub fn subsolar(t: f64) -> (f64, f64) {
    let g = 357.528 + 0.9856003 * t;
    let l = 280.46 + 0.9856474 * t + 1.915 * sin(g) + 0.02 * sin(2.0 * g);
    let tilt = 23.439;
    let lat = (sin(tilt) * sin(l)).asin().to_degrees();
    let ra = (cos(tilt) * sin(l)).atan2(cos(l)).to_degrees();
    (lat, (ra - (280.46061837 + 360.98564736629 * t) + 180.0).rem_euclid(360.0) - 180.0)
}

// ---------------------------------------------------------------- the moon

type Rings = Vec<Vec<(f64, f64)>>;

/// Reads the rings of one shape: how many, then each one's length and its points.
fn rings(b: &mut impl Iterator<Item = i16>, scale: f64) -> Rings {
    let n = b.next().unwrap_or(0);
    (0..n)
        .map(|_| {
            let len = b.next().unwrap_or(0);
            (0..len).map_while(|_| Some((b.next()? as f64 / scale, b.next()? as f64 / scale))).collect()
        })
        .collect()
}
fn words(b: &'static [u8]) -> impl Iterator<Item = i16> {
    b.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]))
}

/// The moon's seas, from pale to dark, on a disc of radius 1.
fn seas() -> &'static [Rings; 4] {
    static SEAS: OnceLock<[Rings; 4]> = OnceLock::new();
    SEAS.get_or_init(|| {
        let mut b = words(include_bytes!("../../../assets/moon.bin"));
        std::array::from_fn(|_| rings(&mut b, 30000.0))
    })
}

const MOON: Rgb = Rgb::hex(0xf7e9c4);
const SEAS: [Rgb; 4] = [Rgb::hex(0xeedbb0), Rgb::hex(0xe3cea2), Rgb::hex(0xcdb78b), Rgb::hex(0xbaa47b)];
const MOON_DARK: Rgb = Rgb::hex(0x15304a);

fn disc(cr: &cairo::Context, cx: f64, cy: f64, r: f64, c: Rgb) {
    x::set(cr, c);
    cr.new_sub_path();
    cr.arc(cx, cy, r, 0.0, TAU);
    let _ = cr.fill();
}

fn set_alpha(cr: &cairo::Context, c: Rgb, a: f64) {
    let (r, g, b) = c.f();
    cr.set_source_rgba(r, g, b, a);
}

/// The moon as it looks at elongation `e`: lit from the right while it grows, from the left while
/// it shrinks. Under 15 px it keeps only its biggest seas, or they'd blur.
pub fn moon(cr: &cairo::Context, cx: f64, cy: f64, r: f64, e: f64) {
    let big = r > 15.0;
    disc(cr, cx, cy, r, MOON);
    for (i, (shapes, c)) in seas().iter().zip(SEAS).enumerate() {
        if !big && i != 2 {
            continue;
        }
        x::set(cr, c);
        for ring in shapes.iter().filter(|q| big || area(q) > 0.02) {
            for (i, (px, py)) in ring.iter().enumerate() {
                let (px, py) = (cx + px * r, cy + py * r);
                if i == 0 { cr.move_to(px, py) } else { cr.line_to(px, py) }
            }
            cr.close_path();
        }
        // the light patches inside a sea run the other way round
        let _ = cr.fill();
    }
    if lit(e) < 0.996 {
        // the dark side lies over it, so the seas show through
        let r = r + 0.15;
        let growing = e.rem_euclid(360.0) < 180.0;
        let side = if growing { 1.0 } else { -1.0 };
        cr.new_sub_path();
        if growing {
            cr.arc_negative(cx, cy, r, -PI / 2.0, PI / 2.0);
        } else {
            cr.arc(cx, cy, r, -PI / 2.0, PI / 2.0);
        }
        for i in 0..=32 {
            let a = PI / 2.0 - PI * i as f64 / 32.0;
            cr.line_to(cx + side * r * cos(e) * a.cos(), cy + r * a.sin());
        }
        cr.close_path();
        set_alpha(cr, MOON_DARK, if big { 0.82 } else { 0.94 });
        let _ = cr.fill();
    }
}

fn area(q: &[(f64, f64)]) -> f64 {
    q.iter().zip(q.iter().cycle().skip(1)).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum::<f64>().abs() / 2.0
}

// ---------------------------------------------------------------- the Earth

type V3 = [f64; 3];

fn at(lat: f64, lon: f64) -> V3 {
    [cos(lat) * cos(lon), cos(lat) * sin(lon), sin(lat)]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The Earth from far away: which way is right and up on the picture, and the point under us.
pub struct Globe {
    right: V3,
    up: V3,
    under: V3,
    pub cx: f64,
    pub cy: f64,
    pub r: f64,
}

impl Globe {
    fn new(right: V3, under: V3, (cx, cy, r): (f64, f64, f64)) -> Globe {
        let (a, b) = (under, right);
        let up = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
        Globe { right, up, under, cx, cy, r }
    }
    /// From above the north pole, the sun on the left.
    pub fn from_north(t: f64, at: (f64, f64, f64)) -> Globe {
        let lon = subsolar(t).1 + 180.0;
        Globe::new([cos(lon), sin(lon), 0.0], [0.0, 0.0, 1.0], at)
    }

    /// On a disc of radius 1: x, y (down), and how much it faces us (under 0: behind).
    fn project(&self, q: V3) -> (f64, f64, f64) {
        (dot(q, self.right), -dot(q, self.up), dot(q, self.under))
    }
    fn px(&self, x: f64, y: f64) -> (f64, f64) {
        (self.cx + self.r * x, self.cy + self.r * y)
    }
    /// Where a place is on the picture.
    pub fn place(&self, lat: f64, lon: f64) -> (f64, f64) {
        let (x, y, _) = self.project(at(lat, lon));
        self.px(x, y)
    }

    /// Sea, land, and the night side.
    pub fn draw(&self, cr: &cairo::Context, p: &Palette, card: Rgb, t: f64) {
        disc(cr, self.cx, self.cy, self.r, p.blue.mix(card, 0.78));
        x::set(cr, p.green.mix(card, 0.55));
        for ring in land() {
            self.outline(cr, ring);
        }
        let _ = cr.fill();
        // night: the dark half of the edge, and back along the line where the sun sets
        let (lat, lon) = subsolar(t);
        let (nx, ny, nz) = self.project(at(lat, lon));
        let sun = ny.atan2(nx);
        cr.new_sub_path();
        cr.arc(self.cx, self.cy, self.r, sun + PI / 2.0, sun + PI * 1.5);
        for i in 0..=60 {
            let a = -PI / 2.0 + PI * i as f64 / 60.0;
            let (u, v) = (a.cos() * -nz, a.sin());
            let (x, y) = self.px(u * sun.cos() - v * sun.sin(), u * sun.sin() + v * sun.cos());
            cr.line_to(x, y);
        }
        cr.close_path();
        set_alpha(cr, p.base, 0.6);
        let _ = cr.fill();
    }

    /// Adds a piece of land to the path; where it goes behind, it follows the edge.
    fn outline(&self, cr: &cairo::Context, ring: &[V3]) {
        let pts: Vec<_> = ring.iter().map(|q| self.project(*q)).collect();
        if !pts.iter().any(|q| q.2 > 0.0) {
            return;
        }
        cr.new_sub_path();
        let mut edge: Option<f64> = None;
        for (x, y, z) in pts {
            if z >= 0.0 {
                edge = None;
                let (x, y) = self.px(x, y);
                cr.line_to(x, y);
                continue;
            }
            let a = y.atan2(x);
            let from = edge.unwrap_or(a);
            let turn = (a - from + PI).rem_euclid(TAU) - PI;
            let steps = (turn.abs() / 0.06) as usize + 1;
            for i in 1..=steps {
                let a = from + turn * i as f64 / steps as f64;
                let (x, y) = self.px(a.cos(), a.sin());
                cr.line_to(x, y);
            }
            edge = Some(a);
        }
        cr.close_path();
    }
}

/// The coastlines (Natural Earth 1:110m, public domain), with points at most 4° apart.
fn land() -> &'static [Vec<V3>] {
    static LAND: OnceLock<Vec<Vec<V3>>> = OnceLock::new();
    LAND.get_or_init(|| {
        let coast = rings(&mut words(include_bytes!("../../../assets/land.bin")), 100.0);
        let fine = |ring: &Vec<(f64, f64)>| {
            let mut out = vec![];
            for (a, b) in ring.iter().zip(ring.iter().skip(1)) {
                let n = (((a.0 - b.0).abs().max((a.1 - b.1).abs())) / 4.0).max(1.0) as usize;
                out.extend((0..n).map(|i| i as f64 / n as f64).map(|f| at(a.1 + (b.1 - a.1) * f, a.0 + (b.0 - a.0) * f)));
            }
            out
        };
        coast.iter().map(fine).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> f64 {
        days(NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, min, 0).unwrap().and_utc().timestamp())
    }

    #[test]
    fn the_moon_is_where_the_almanac_says() {
        let near = |a: f64, b: f64| (a - b).abs() * 24.0 < 1.5;
        let t = utc(2026, 12, 10, 12, 0);
        assert!(near(next(utc(2026, 12, 1, 0, 0), 0.0), utc(2026, 12, 9, 0, 52)), "new moon");
        assert!(near(next(t, 180.0), utc(2026, 12, 24, 1, 28)), "full moon");
        assert_eq!(phase_name(elongation(t)), "Thin crescent");
        assert_eq!(phase_name(elongation(utc(2026, 12, 24, 1, 0))), "Full moon");
        assert!(lit(0.0) < 0.001 && lit(180.0) > 0.999 && (lit(90.0) - 0.5).abs() < 0.001);
        assert_eq!(unix(days(1_798_000_000)), 1_798_000_000);
    }

    #[test]
    fn the_sun_is_over_the_right_place() {
        let (lat, lon) = subsolar(utc(2026, 12, 21, 12, 0));
        assert!((lat + 23.43).abs() < 0.05, "midwinter: {lat}");
        assert!(lon.abs() < 1.5, "noon in Greenwich: {lon}");
        assert!(subsolar(utc(2027, 3, 20, 20, 25)).0.abs() < 0.1, "spring");
    }

    #[test]
    fn the_shapes_are_whole() {
        assert!(seas().iter().all(|s| s.len() > 10 && s.iter().flatten().all(|(x, y)| x.hypot(*y) < 1.05)));
        assert_eq!(land().len(), 127);
        // from above the pole with the sun on the left, noon is left and the evening is below
        let t = utc(2026, 12, 23, 13, 0);
        let g = Globe::from_north(t, (0.0, 0.0, 1.0));
        let noon = subsolar(t).1;
        assert!(g.place(0.0, noon).0 < -0.99 && g.place(0.0, noon + 90.0).1 > 0.99);
    }
}
