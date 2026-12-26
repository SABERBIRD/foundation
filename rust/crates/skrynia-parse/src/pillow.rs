//! The few Pillow image operations the Python reader uses, done exactly as Pillow 13 does them
//! (`libImaging/Resample.c`, `Reduce.c`, `Filter.c`, `Convert.c`, `Image.resize`, `Image.thumbnail`,
//! `ImageStat`), so that a picture's perceptual hash, colours and quality come out the same number for
//! number as the archive's Python reader wrote them.
//!
//! Only 8-bit images with 1 to 4 bands are handled: `L`, `LA`, `RGB`, `RGBA`. Pixels are packed, band
//! after band (Pillow keeps 3-band pixels in 4 bytes; the arithmetic per band is the same).

/// An 8-bit image, row after row, `bands` bytes per pixel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raster {
    pub width: usize,
    pub height: usize,
    pub bands: usize,
    pub pixels: Vec<u8>,
}

impl Raster {
    pub fn new(width: usize, height: usize, bands: usize) -> Self {
        Self {
            width,
            height,
            bands,
            pixels: vec![0; width * height * bands],
        }
    }

    fn row(&self, y: usize) -> &[u8] {
        let n = self.width * self.bands;
        &self.pixels[y * n..(y + 1) * n]
    }

    /// `Image.crop` on whole pixels.
    pub fn crop(&self, x0: usize, y0: usize, x1: usize, y1: usize) -> Raster {
        let mut out = Raster::new(x1 - x0, y1 - y0, self.bands);
        for y in y0..y1 {
            let src = &self.row(y)[x0 * self.bands..x1 * self.bands];
            let n = out.width * self.bands;
            out.pixels[(y - y0) * n..(y - y0 + 1) * n].copy_from_slice(src);
        }
        out
    }
}

/// `convert("L")` from `L`, `LA`, `RGB` or `RGBA` (ITU-R 601-2 luma in Pillow's fixed point).
pub fn to_l(im: &Raster) -> Raster {
    match im.bands {
        1 => im.clone(),
        2 => Raster {
            width: im.width,
            height: im.height,
            bands: 1,
            pixels: im.pixels.chunks_exact(2).map(|p| p[0]).collect(),
        },
        _ => Raster {
            width: im.width,
            height: im.height,
            bands: 1,
            pixels: im
                .pixels
                .chunks_exact(im.bands)
                .map(|p| {
                    ((u32::from(p[0]) * 19595
                        + u32::from(p[1]) * 38470
                        + u32::from(p[2]) * 7471
                        + 0x8000)
                        >> 16) as u8
                })
                .collect(),
        },
    }
}

/// `convert("RGB")` from `L`, `LA`, `RGB` or `RGBA`: grey is repeated, alpha dropped.
pub fn to_rgb(im: &Raster) -> Raster {
    let pixels = match im.bands {
        1 => im.pixels.iter().flat_map(|&v| [v, v, v]).collect(),
        2 => im
            .pixels
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0]])
            .collect(),
        3 => im.pixels.clone(),
        _ => im
            .pixels
            .chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect(),
    };
    Raster {
        width: im.width,
        height: im.height,
        bands: 3,
        pixels,
    }
}

/// The EXIF orientation as Pillow's `exif_transpose` applies it (2 … 8; anything else leaves it).
pub fn exif_transpose(im: &Raster, orientation: u32) -> Raster {
    let (w, h, b) = (im.width, im.height, im.bands);
    // where the output pixel (x, y) comes from, for each orientation
    let swap = matches!(orientation, 5..=8);
    let (ow, oh) = if swap { (h, w) } else { (w, h) };
    if !(2..=8).contains(&orientation) {
        return im.clone();
    }
    let mut out = Raster::new(ow, oh, b);
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),         // FLIP_LEFT_RIGHT
                3 => (w - 1 - x, h - 1 - y), // ROTATE_180
                4 => (x, h - 1 - y),         // FLIP_TOP_BOTTOM
                5 => (y, x),                 // TRANSPOSE
                6 => (y, h - 1 - x),         // ROTATE_270
                7 => (w - 1 - y, h - 1 - x), // TRANSVERSE
                _ => (w - 1 - y, x),         // 8: ROTATE_90
            };
            let s = (sy * w + sx) * b;
            let d = (y * ow + x) * b;
            out.pixels[d..d + b].copy_from_slice(&im.pixels[s..s + b]);
        }
    }
    out
}

/// The resampling filters Pillow offers here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    Bicubic,
    Lanczos,
}

impl Filter {
    fn support(self) -> f64 {
        match self {
            Filter::Bicubic => 2.0,
            Filter::Lanczos => 3.0,
        }
    }

    fn weight(self, x: f64) -> f64 {
        match self {
            Filter::Bicubic => {
                let a = -0.5;
                let x = x.abs();
                if x < 1.0 {
                    ((a + 2.0) * x - (a + 3.0)) * x * x + 1.0
                } else if x < 2.0 {
                    (((x - 5.0) * x + 8.0) * x - 4.0) * a
                } else {
                    0.0
                }
            }
            Filter::Lanczos => {
                if (-3.0..3.0).contains(&x) {
                    sinc(x) * sinc(x / 3.0)
                } else {
                    0.0
                }
            }
        }
    }
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        return 1.0;
    }
    let x = x * std::f64::consts::PI;
    x.sin() / x
}

const PRECISION_BITS: u32 = 32 - 8 - 2;

fn clip8(v: i32) -> u8 {
    (v >> PRECISION_BITS).clamp(0, 255) as u8
}

struct Coeffs {
    ksize: usize,
    bounds: Vec<(usize, usize)>,
    kk: Vec<i32>,
}

/// `precompute_coeffs` + `normalize_coeffs_8bpc`. The box edges are C `float`s, as in Pillow.
fn coeffs(in_size: usize, in0: f32, in1: f32, out_size: usize, filter: Filter) -> Coeffs {
    let scale = f64::from(in1 - in0) / out_size as f64;
    let filterscale = scale.max(1.0);
    let support = filter.support() * filterscale;
    let ksize = support.ceil() as usize * 2 + 1;
    let inv = 1.0 / filterscale;
    let mut bounds = Vec::with_capacity(out_size);
    let mut pre = vec![0.0f64; out_size * ksize];
    for xx in 0..out_size {
        let center = f64::from(in0) + (xx as f64 + 0.5) * scale;
        let mut ww = 0.0;
        let xmin = ((center - support + 0.5) as i64).max(0) as usize;
        let xmax = ((center + support + 0.5) as i64).min(in_size as i64) as usize - xmin;
        let k = &mut pre[xx * ksize..(xx + 1) * ksize];
        for (x, slot) in k.iter_mut().enumerate().take(xmax) {
            let w = filter.weight((x as f64 + xmin as f64 - center + 0.5) * inv);
            *slot = w;
            ww += w;
        }
        if ww != 0.0 {
            for slot in k.iter_mut().take(xmax) {
                *slot /= ww;
            }
        }
        bounds.push((xmin, xmax));
    }
    let one = f64::from(1u32 << PRECISION_BITS);
    let kk = pre
        .iter()
        .map(|&v| {
            if v < 0.0 {
                (-0.5 + v * one) as i32
            } else {
                (0.5 + v * one) as i32
            }
        })
        .collect();
    Coeffs { ksize, bounds, kk }
}

fn horizontal(im: &Raster, out_h: usize, offset: usize, c: &Coeffs) -> Raster {
    let out_w = c.bounds.len();
    let b = im.bands;
    let mut out = Raster::new(out_w, out_h, b);
    for yy in 0..out_h {
        let line = im.row(yy + offset);
        for (xx, &(xmin, xmax)) in c.bounds.iter().enumerate() {
            let k = &c.kk[xx * c.ksize..];
            for band in 0..b {
                let mut ss: i32 = 1 << (PRECISION_BITS - 1);
                for x in 0..xmax {
                    ss = ss.wrapping_add(i32::from(line[(x + xmin) * b + band]).wrapping_mul(k[x]));
                }
                out.pixels[(yy * out_w + xx) * b + band] = clip8(ss);
            }
        }
    }
    out
}

fn vertical(im: &Raster, c: &Coeffs) -> Raster {
    let out_h = c.bounds.len();
    let (w, b) = (im.width, im.bands);
    let mut out = Raster::new(w, out_h, b);
    for (yy, &(ymin, ymax)) in c.bounds.iter().enumerate() {
        let k = &c.kk[yy * c.ksize..];
        for xx in 0..w {
            for band in 0..b {
                let mut ss: i32 = 1 << (PRECISION_BITS - 1);
                for (y, &ky) in k.iter().enumerate().take(ymax) {
                    let v = im.pixels[((y + ymin) * w + xx) * b + band];
                    ss = ss.wrapping_add(i32::from(v).wrapping_mul(ky));
                }
                out.pixels[(yy * w + xx) * b + band] = clip8(ss);
            }
        }
    }
    out
}

/// `ImagingResample` (`ImagingResampleInner`).
fn resample(im: &Raster, xsize: usize, ysize: usize, filter: Filter, bx: [f32; 4]) -> Raster {
    let need_h = xsize != im.width || bx[0] != 0.0 || bx[2] != xsize as f32;
    let need_v = ysize != im.height || bx[1] != 0.0 || bx[3] != ysize as f32;
    let (iw, ih) = (im.width as i64, im.height as i64);
    let horizontal_first =
        !((ih - ysize as i64) > 0 && (ih - ysize as i64) > (iw - xsize as i64) * 2);
    let mut vert = if (need_h && horizontal_first) || need_v {
        Some(coeffs(im.height, bx[1], bx[3], ysize, filter))
    } else {
        None
    };
    let mut current: Option<Raster> = None;
    if horizontal_first {
        if need_h {
            let v = vert.as_mut().expect("vertical coefficients");
            let first = v.bounds[0].0;
            let last = v.bounds[ysize - 1].0 + v.bounds[ysize - 1].1;
            for bound in v.bounds.iter_mut() {
                bound.0 -= first;
            }
            let hc = coeffs(im.width, bx[0], bx[2], xsize, filter);
            current = Some(horizontal(im, last - first, first, &hc));
        }
        if need_v {
            let src = current.as_ref().unwrap_or(im);
            current = Some(vertical(src, vert.as_ref().expect("vertical coefficients")));
        }
    } else {
        if need_v {
            current = Some(vertical(im, vert.as_ref().expect("vertical coefficients")));
        }
        if need_h {
            let hc = coeffs(im.width, bx[0], bx[2], xsize, filter);
            let src = current.as_ref().unwrap_or(im);
            current = Some(horizontal(src, ysize, 0, &hc));
        }
    }
    current.unwrap_or_else(|| im.clone())
}

/// `division_UINT32`: the fixed-point reciprocal Pillow multiplies by, computed in C `float`.
fn division(divider: u32) -> u32 {
    let max_dividend = (1u32 << 8).wrapping_mul(divider);
    let max_int = (1u32 << 30) as f32 * 4.0;
    (max_int / max_dividend as f32) as u32
}

/// `Image.reduce(factor, box)`: box averages, the last row and column from what is left.
pub fn reduce(im: &Raster, fx: usize, fy: usize, bx: (usize, usize, usize, usize)) -> Raster {
    let (x0, y0) = (bx.0, bx.1);
    let (bw, bh) = (bx.2 - bx.0, bx.3 - bx.1);
    if fx == 1 && fy == 1 {
        return im.crop(bx.0, bx.1, bx.2, bx.3);
    }
    let b = im.bands;
    let (ow, oh) = ((bw - 1) / fx + 1, (bh - 1) / fy + 1);
    let mut out = Raster::new(ow, oh, b);
    let mut cell = |x: usize, y: usize, xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
        let n = (xs.len() * ys.len()) as u32;
        let multiplier = division(n);
        let amend = n / 2;
        for band in 0..b {
            let mut ss = amend;
            for yy in ys.clone() {
                for xx in xs.clone() {
                    ss += u32::from(im.pixels[(yy * im.width + xx) * b + band]);
                }
            }
            out.pixels[(y * ow + x) * b + band] =
                ((u64::from(ss) * u64::from(multiplier)) >> 24) as u8;
        }
    };
    for y in 0..bh / fy {
        for x in 0..bw / fx {
            cell(
                x,
                y,
                x0 + x * fx..x0 + (x + 1) * fx,
                y0 + y * fy..y0 + (y + 1) * fy,
            );
        }
    }
    if bw % fx != 0 {
        let x = bw / fx;
        for y in 0..bh / fy {
            cell(x, y, x0 + x * fx..x0 + bw, y0 + y * fy..y0 + (y + 1) * fy);
        }
    }
    if bh % fy != 0 {
        let y = bh / fy;
        for x in 0..bw / fx {
            cell(x, y, x0 + x * fx..x0 + (x + 1) * fx, y0 + y * fy..y0 + bh);
        }
    }
    if bw % fx != 0 && bh % fy != 0 {
        let (x, y) = (bw / fx, bh / fy);
        cell(x, y, x0 + x * fx..x0 + bw, y0 + y * fy..y0 + bh);
    }
    out
}

/// `Image.resize(size, filter, box, reducing_gap)` for an image without alpha.
pub fn resize(
    im: &Raster,
    size: (usize, usize),
    filter: Filter,
    bx: Option<[f64; 4]>,
    gap: Option<f64>,
) -> Raster {
    let mut bx = bx.unwrap_or([0.0, 0.0, im.width as f64, im.height as f64]);
    if (im.width, im.height) == size && bx == [0.0, 0.0, im.width as f64, im.height as f64] {
        return im.clone();
    }
    let mut src: std::borrow::Cow<Raster> = std::borrow::Cow::Borrowed(im);
    if let Some(gap) = gap {
        let fx = (((bx[2] - bx[0]) / size.0 as f64 / gap) as usize).max(1);
        let fy = (((bx[3] - bx[1]) / size.1 as f64 / gap) as usize).max(1);
        if fx > 1 || fy > 1 {
            let support = filter.support() - 0.5;
            let sx = support * ((bx[2] - bx[0]) / size.0 as f64);
            let sy = support * ((bx[3] - bx[1]) / size.1 as f64);
            let rb = (
                ((bx[0] - sx) as i64).max(0) as usize,
                ((bx[1] - sy) as i64).max(0) as usize,
                ((bx[2] + sx).ceil() as usize).min(im.width),
                ((bx[3] + sy).ceil() as usize).min(im.height),
            );
            src = std::borrow::Cow::Owned(reduce(im, fx, fy, rb));
            bx = [
                (bx[0] - rb.0 as f64) / fx as f64,
                (bx[1] - rb.1 as f64) / fy as f64,
                (bx[2] - rb.0 as f64) / fx as f64,
                (bx[3] - rb.1 as f64) / fy as f64,
            ];
        }
    }
    let fb = bx.map(|v| v as f32);
    // a box of whole pixels the size of the result is a crop
    if fb[0] - (fb[0] as i32) as f32 == 0.0
        && fb[2] - fb[0] == size.0 as f32
        && fb[1] - (fb[1] as i32) as f32 == 0.0
        && fb[3] - fb[1] == size.1 as f32
    {
        return src.crop(
            fb[0] as usize,
            fb[1] as usize,
            fb[2] as usize,
            fb[3] as usize,
        );
    }
    resample(&src, size.0, size.1, filter, fb)
}

/// `Image.thumbnail(size)` with its defaults (bicubic, reducing gap 2), for an image without alpha.
pub fn thumbnail(im: &Raster, size: (usize, usize)) -> Raster {
    let (x, y) = size;
    if x >= im.width && y >= im.height {
        return im.clone();
    }
    let aspect = im.width as f64 / im.height as f64;
    let round_aspect = |number: f64, key: &dyn Fn(f64) -> f64| -> usize {
        let (lo, hi) = (number.floor(), number.ceil());
        // Python's min() keeps the first of equal keys
        let pick = if key(hi) < key(lo) { hi } else { lo };
        (pick as usize).max(1)
    };
    let (fx, fy) = if x as f64 / y as f64 >= aspect {
        let yf = y as f64;
        (round_aspect(yf * aspect, &|n| (aspect - n / yf).abs()), y)
    } else {
        let xf = x as f64;
        (
            x,
            round_aspect(xf / aspect, &|n| {
                if n == 0.0 {
                    0.0
                } else {
                    (aspect - xf / n).abs()
                }
            }),
        )
    };
    if (im.width, im.height) == (fx, fy) {
        return im.clone();
    }
    resize(im, (fx, fy), Filter::Bicubic, None, Some(2.0))
}

/// `ImageFilter.Kernel((3, 3), kernel, scale, offset)` on a one-band image.
pub fn kernel3x3(im: &Raster, kernel: [f32; 9], scale: f32, offset: f32) -> Raster {
    assert_eq!(im.bands, 1, "only one-band images");
    let (w, h) = (im.width, im.height);
    if w < 3 || h < 3 {
        return im.clone();
    }
    let k: Vec<f32> = kernel.iter().map(|v| v / scale).collect();
    let offset = offset + 0.5;
    let mut out = im.clone();
    let px = &im.pixels;
    let at = |x: usize, y: usize| px[y * w + x] as f32;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let row = |yy: usize, kk: &[f32]| {
                at(x - 1, yy) * kk[0] + at(x, yy) * kk[1] + at(x + 1, yy) * kk[2]
            };
            let mut ss = offset;
            ss += row(y + 1, &k[0..3]);
            ss += row(y, &k[3..6]);
            ss += row(y - 1, &k[6..9]);
            out.pixels[y * w + x] = ss.clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// `Image.histogram()` of a one-band image.
pub fn histogram(im: &Raster) -> [u64; 256] {
    let mut h = [0u64; 256];
    for &v in &im.pixels {
        h[usize::from(v)] += 1;
    }
    h
}

/// Python's `int / int`: the quotient correctly rounded to the nearest float.
pub fn int_div(a: u128, b: u128) -> f64 {
    if a == 0 || b == 0 {
        return 0.0;
    }
    if a < (1 << 53) && b < (1 << 53) {
        return a as f64 / b as f64;
    }
    // shift the dividend as far as it goes, so the quotient has far more bits than a float keeps;
    // a remainder is kept as a sticky lowest bit, and the conversion then rounds as Python does
    let s = a.leading_zeros() - 1;
    let num = a << s;
    let mut q = num / b;
    if !num.is_multiple_of(b) {
        q |= 1;
    }
    q as f64 * 2f64.powi(-(s as i32))
}

/// `ImageStat.Stat(image)`: mean and variance of a one-band image from its histogram.
pub fn stat(h: &[u64; 256]) -> (f64, f64) {
    let count: u128 = h.iter().map(|&v| u128::from(v)).sum();
    let sum: u128 = h
        .iter()
        .enumerate()
        .map(|(j, &v)| j as u128 * u128::from(v))
        .sum();
    let sum2: u128 = h
        .iter()
        .enumerate()
        .map(|(j, &v)| (j * j) as u128 * u128::from(v))
        .sum();
    if count == 0 {
        return (0.0, 0.0);
    }
    let mean = int_div(sum, count);
    let var = (sum2 as f64 - int_div(sum * sum, count)) / count as f64;
    (mean, var)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn division_is_pillows() {
        assert_eq!(division(4), 1 << 22);
        assert_eq!(division(3), 5_592_405);
    }

    #[test]
    fn int_div_rounds_like_python() {
        assert_eq!(int_div(7, 2), 3.5);
        let big: u128 = 70_000_000_000_000_001;
        assert_eq!(int_div(big, 3), 23_333_333_333_333_333.0);
        assert_eq!(int_div(big * 4, 4), big as f64);
    }

    #[test]
    fn transpose_round_trip() {
        let im = Raster {
            width: 3,
            height: 2,
            bands: 1,
            pixels: vec![1, 2, 3, 4, 5, 6],
        };
        assert_eq!(exif_transpose(&im, 6).pixels, vec![4, 1, 5, 2, 6, 3]);
        assert_eq!(exif_transpose(&im, 8).pixels, vec![3, 6, 2, 5, 1, 4]);
        assert_eq!(exif_transpose(&exif_transpose(&im, 3), 3), im);
    }
}
