//! The wallpaper page's thumbnail and the wallpaper's accent colour. Both come from one decode
//! of the picture, which is slow for big files (a 3K PNG is ~150 ms), so it runs on the work
//! queue and the result is cached in ~/.cache/dusk/thumbs — the next time it's instant.

use super::wallaccent;
use dusk_core::Rgb;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

pub const W: u32 = 240;
pub const H: u32 = 135;
/// Bump when the thumbnail or accent maths change, so old cache files are ignored.
const VERSION: u32 = 1;

/// A cover-cropped W×H thumbnail, RGBA.
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

pub struct Loaded {
    pub thumb: Option<Pixels>,
    pub accent: Option<Rgb>,
}

fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| dusk_core::config::home().join(".cache")).join("dusk/thumbs")
}

/// Cache name for `path` as it is now (size and mtime, so an edited file is read again).
fn key(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (VERSION, path, m.len(), m.modified().ok()).hash(&mut h);
    Some(format!("{:016x}", h.finish()))
}

fn from_cache(dir: &Path, key: &str) -> Option<Loaded> {
    let accent = std::fs::read_to_string(dir.join(format!("{key}.accent"))).ok()?;
    let accent = match accent.split_whitespace().map(|n| n.parse::<u8>()).collect::<Result<Vec<_>, _>>().ok()?.as_slice() {
        [r, g, b] => Some(Rgb(*r, *g, *b)),
        _ => None,
    };
    let img = image::open(dir.join(format!("{key}.png"))).ok()?.to_rgba8();
    Some(Loaded { thumb: Some(Pixels { w: img.width(), h: img.height(), rgba: img.into_raw() }), accent })
}

/// Read `path` (from the cache when possible). Runs on the work queue.
pub fn load(path: &Path) -> Loaded {
    let none = Loaded { thumb: None, accent: None };
    let Some(key) = key(path) else { return none };
    let dir = cache_dir();
    if let Some(l) = from_cache(&dir, &key) {
        return l;
    }
    let Ok(img) = image::open(path) else { return none };
    let small = img.thumbnail(96, 96).to_rgba8();
    let accent = wallaccent::pick(small.pixels().filter(|p| p[3] > 127).map(|p| [p[0], p[1], p[2]])).map(|[r, g, b]| Rgb(r, g, b));
    // cover-crop to W×H; thumbnail_exact box-filters, far quicker than a Triangle resize of the full picture
    let s = (W as f64 / img.width().max(1) as f64).max(H as f64 / img.height().max(1) as f64);
    let (nw, nh) = (((img.width() as f64) * s).ceil().max(1.0) as u32, ((img.height() as f64) * s).ceil().max(1.0) as u32);
    let scaled = img.thumbnail_exact(nw, nh).to_rgba8();
    let (ox, oy) = (nw.saturating_sub(W) / 2, nh.saturating_sub(H) / 2);
    let crop = image::imageops::crop_imm(&scaled, ox, oy, W.min(nw), H.min(nh)).to_image();
    // best effort: a failed write only means decoding again next time
    if std::fs::create_dir_all(&dir).is_ok() && crop.save_with_format(dir.join(format!("{key}.png")), image::ImageFormat::Png).is_ok() {
        let a = accent.map(|Rgb(r, g, b)| format!("{r} {g} {b}")).unwrap_or_else(|| "-".into());
        let _ = std::fs::write(dir.join(format!("{key}.accent")), a);
    }
    Loaded { thumb: Some(Pixels { w: crop.width(), h: crop.height(), rgba: crop.into_raw() }), accent }
}

/// A cairo surface for the thumbnail; see-through parts are laid over `base`.
pub fn surface(px: &Pixels, base: Rgb) -> Option<cairo::ImageSurface> {
    let mut surf = cairo::ImageSurface::create(cairo::Format::Rgb24, px.w as i32, px.h as i32).ok()?;
    let stride = surf.stride() as usize;
    {
        let mut d = surf.data().ok()?;
        for (i, p) in px.rgba.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i % px.w as usize, i / px.w as usize);
            let a = p[3] as u32;
            let bl = |c: u8, b: u8| ((c as u32 * a + b as u32 * (255 - a)) / 255) as u8;
            let o = y * stride + x * 4;
            d[o] = bl(p[2], base.2);
            d[o + 1] = bl(p[1], base.1);
            d[o + 2] = bl(p[0], base.0);
            d[o + 3] = 255;
        }
    }
    Some(surf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_is_cover_cropped_and_cached() {
        let tmp = std::env::temp_dir().join(format!("dusk-thumb-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        std::env::set_var("XDG_CACHE_HOME", &tmp);
        let pic = tmp.join("wide.png");
        let img = image::RgbaImage::from_fn(800, 200, |x, _| if x < 400 { image::Rgba([230, 60, 140, 255]) } else { image::Rgba([40, 40, 200, 255]) });
        img.save(&pic).unwrap();
        let a = load(&pic);
        let t = a.thumb.as_ref().unwrap();
        assert_eq!((t.w, t.h), (W, H));
        assert_eq!(t.rgba.len(), (W * H * 4) as usize);
        // second time comes from the cache, same answer
        let b = load(&pic);
        // its two cache files (other tests may cache their own pictures here too)
        let k = key(&pic).unwrap();
        let mine = std::fs::read_dir(tmp.join("dusk/thumbs")).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&k)).count();
        assert_eq!(mine, 2);
        assert_eq!(a.accent, b.accent);
        assert_eq!(b.thumb.unwrap().rgba, t.rgba);
        assert!(load(&tmp.join("missing.png")).thumb.is_none());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
