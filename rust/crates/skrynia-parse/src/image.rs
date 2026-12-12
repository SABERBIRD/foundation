//! `images.py`: what is cheap to take from a picture in one opening — size, EXIF, the pixel hash, the
//! perceptual hash, the colours, how good the frame is, and the preview.

use sha2::{Digest, Sha256};

use crate::decode::Picture;
use crate::exif::Exif;
use crate::pillow::{self, Filter, Raster};

/// `images.VERSION`.
pub const VERSION: i64 = 4;

/// One colour of the picture: its name, its share of the pixels and whether it is a main colour or an
/// accent.
#[derive(Debug, Clone, PartialEq)]
pub struct Colour {
    pub name: &'static str,
    pub share: f64,
    pub role: &'static str,
}

/// `images.quality`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quality {
    pub sharp: f64,
    pub clipped: f64,
    pub brightness: f64,
    pub contrast: f64,
}

/// `images.analyze`.
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    pub format: &'static str,
    /// As the picture is shown, after the EXIF rotation.
    pub width: usize,
    pub height: usize,
    pub frames: usize,
    pub exif: Exif,
    pub pixel_hash: String,
    pub dhash: String,
    pub palette: Vec<Colour>,
    pub quality: Quality,
}

/// Python's `round(x, digits)`.
pub fn py_round(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

/// Python's `x % 1.0`.
fn py_mod1(x: f64) -> f64 {
    let m = x % 1.0;
    if m != 0.0 && m < 0.0 {
        m + 1.0
    } else if m == 0.0 {
        0.0
    } else {
        m
    }
}

/// `colorsys.rgb_to_hsv`.
fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let maxc = r.max(g).max(b);
    let minc = r.min(g).min(b);
    let rangec = maxc - minc;
    let v = maxc;
    if minc == maxc {
        return (0.0, 0.0, v);
    }
    let s = rangec / maxc;
    let rc = (maxc - r) / rangec;
    let gc = (maxc - g) / rangec;
    let bc = (maxc - b) / rangec;
    let h = if r == maxc {
        bc - gc
    } else if g == maxc {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    (py_mod1(h / 6.0), s, v)
}

/// `images._named_color`.
fn named_colour(h: f64, s: f64, v: f64) -> &'static str {
    if v < 0.18 {
        return "чорний";
    }
    if s < 0.15 {
        return if v > 0.85 { "білий" } else { "сірий" };
    }
    let deg = h * 360.0;
    if !(45.0..345.0).contains(&deg) && v < 0.55 {
        return "коричневий";
    }
    match deg {
        d if !(15.0..345.0).contains(&d) => "червоний",
        d if d < 40.0 => "помаранчевий",
        d if d < 70.0 => "жовтий",
        d if d < 165.0 => "зелений",
        d if d < 200.0 => "блакитний",
        d if d < 255.0 => "синій",
        d if d < 290.0 => "фіолетовий",
        _ => "рожевий",
    }
}

const NEUTRAL: [&str; 3] = ["чорний", "білий", "сірий"];

/// Count in first-seen order, then sort by count, highest first, keeping that order among equals
/// (Python's dict and stable `sorted`).
fn ranked(seen: &[(&'static str, usize)]) -> Vec<(&'static str, usize)> {
    let mut v = seen.to_vec();
    v.sort_by_key(|b| std::cmp::Reverse(b.1));
    v
}

fn bump(counts: &mut Vec<(&'static str, usize)>, name: &'static str) {
    match counts.iter_mut().find(|(n, _)| *n == name) {
        Some(c) => c.1 += 1,
        None => counts.push((name, 1)),
    }
}

/// `images.palette`: main colours (at least a fifth of the pixels) and accents, vivid colours that
/// take little room but catch the eye.
pub fn palette(rgb: &Raster) -> Vec<Colour> {
    let small = pillow::resize(rgb, (64, 64), Filter::Bicubic, None, None);
    let (mut counts, mut vivid) = (Vec::new(), Vec::new());
    for p in small.pixels.chunks_exact(3) {
        let (h, s, v) = rgb_to_hsv(
            f64::from(p[0]) / 255.0,
            f64::from(p[1]) / 255.0,
            f64::from(p[2]) / 255.0,
        );
        let name = named_colour(h, s, v);
        bump(&mut counts, name);
        if !NEUTRAL.contains(&name) && s >= 0.45 && v >= 0.35 {
            bump(&mut vivid, name);
        }
    }
    let total: usize = counts.iter().map(|c| c.1).sum();
    let share = |n: usize| n as f64 / total as f64;
    let mut out: Vec<Colour> = ranked(&counts)
        .into_iter()
        .filter(|&(_, n)| share(n) >= 0.2)
        .take(3)
        .map(|(name, n)| Colour {
            name,
            share: py_round(share(n), 2),
            role: "основний",
        })
        .collect();
    let main: Vec<&str> = out.iter().map(|c| c.name).collect();
    for (name, n) in ranked(&vivid) {
        if !main.contains(&name) && share(n) >= 0.03 {
            out.push(Colour {
                name,
                share: py_round(share(n), 2),
                role: "акцент",
            });
        }
        if out.len() >= 5 {
            break;
        }
    }
    out
}

/// `images.dhash`: 64 bits, each saying whether a pixel of a 9×8 grey copy is brighter than its
/// right neighbour.
pub fn dhash(rgb: &Raster) -> String {
    let g = pillow::resize(&pillow::to_l(rgb), (9, 8), Filter::Lanczos, None, None);
    let px = &g.pixels;
    let mut bits = 0u64;
    for row in 0..8 {
        for col in 0..8 {
            bits = (bits << 1) | u64::from(px[row * 9 + col] > px[row * 9 + col + 1]);
        }
    }
    format!("{bits:016x}")
}

/// `images.quality`: sharpness, clipped pixels, brightness and contrast on a copy whose longer side is
/// 1024, so frames of different sizes compare fairly.
pub fn quality(rgb: &Raster) -> Quality {
    let g = pillow::thumbnail(&pillow::to_l(rgb), (1024, 1024));
    let lap = pillow::kernel3x3(
        &g,
        [0.0, 1.0, 0.0, 1.0, -4.0, 1.0, 0.0, 1.0, 0.0],
        1.0,
        128.0,
    );
    let hist = pillow::histogram(&g);
    let n: u64 = hist.iter().sum::<u64>().max(1);
    let (mean, var) = pillow::stat(&hist);
    let (_, lap_var) = pillow::stat(&pillow::histogram(&lap));
    let clipped: u64 = hist[..3].iter().sum::<u64>() + hist[253..].iter().sum::<u64>();
    Quality {
        sharp: py_round(lap_var, 2),
        clipped: py_round(clipped as f64 / n as f64, 4),
        brightness: py_round(mean, 2),
        contrast: py_round(var.sqrt(), 2),
    }
}

/// Pillow transposes by EXIF only for these formats in `images.analyze`.
fn transposes(format: &str) -> bool {
    matches!(format, "JPEG" | "TIFF" | "WEBP" | "PNG")
}

/// The pixel hash: the stored pixels, plus the EXIF rotation when there is one (the same pixels turned
/// another way are another picture on screen, so a version and not a copy).
pub fn pixel_hash(p: &Picture) -> String {
    let mut h = Sha256::new();
    h.update(format!("{}|({}, {})", p.mode, p.width, p.height).as_bytes());
    h.update(&p.stored);
    let mut out = format!("{:x}", h.finalize());
    if p.exif.orientation != 1 {
        out.push_str(&format!(":r{}", p.exif.orientation));
    }
    out
}

/// `images.analyze`.
pub fn analyze(p: &Picture) -> Analysis {
    let rgb = if transposes(p.format) {
        pillow::exif_transpose(&p.rgb, p.exif.orientation)
    } else {
        p.rgb.clone()
    };
    Analysis {
        format: p.format,
        width: rgb.width,
        height: rgb.height,
        frames: p.frames,
        exif: p.exif.clone(),
        pixel_hash: pixel_hash(p),
        dhash: dhash(&rgb),
        palette: palette(&rgb),
        quality: quality(&rgb),
    }
}

/// `images.make_preview`: a JPEG whose longer side is at most `side`, turned upright, with transparent
/// parts laid on grey. Not byte for byte the Python preview (another JPEG encoder), only the same idea.
pub fn preview(p: &Picture, side: usize) -> Option<Vec<u8>> {
    let mut rgb = p.rgb.clone();
    if let Some(alpha) = &p.alpha {
        for (px, &a) in rgb.pixels.chunks_exact_mut(3).zip(alpha) {
            for c in px.iter_mut() {
                let v = u32::from(*c) * u32::from(a) + 190 * (255 - u32::from(a));
                *c = ((v + 127) / 255) as u8;
            }
        }
    }
    let rgb = pillow::exif_transpose(&rgb, p.exif.orientation);
    let small = pillow::thumbnail(&rgb, (side, side));
    encode_jpeg(&small, 82)
}

/// Encode an RGB raster as a JPEG.
pub fn encode_jpeg(rgb: &Raster, quality: u8) -> Option<Vec<u8>> {
    std::panic::catch_unwind(|| -> std::io::Result<Vec<u8>> {
        let mut c = mozjpeg::Compress::new(mozjpeg::ColorSpace::JCS_RGB);
        c.set_size(rgb.width, rgb.height);
        c.set_quality(f32::from(quality));
        let mut s = c.start_compress(Vec::new())?;
        s.write_scanlines(&rgb.pixels)?;
        s.finish()
    })
    .ok()?
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_wraps_like_python() {
        let (h, s, v) = rgb_to_hsv(1.0, 0.0, 0.5);
        assert!((h - 0.916_666_666_666_666_6).abs() < 1e-15);
        assert_eq!((s, v), (1.0, 1.0));
        assert_eq!(named_colour(h, s, v), "рожевий");
    }

    #[test]
    fn rounding_is_pythons() {
        assert_eq!(py_round(0.125, 2), 0.12);
        assert_eq!(py_round(0.375, 2), 0.38);
    }
}
