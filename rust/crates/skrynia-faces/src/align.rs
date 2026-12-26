//! The face turned, scaled and moved onto the standard 112 × 112 square (the ArcFace template the SFace model
//! was trained on), so that eyes, nose and mouth are where the embedding model expects them. Like OpenCV's
//! `FaceRecognizerSF::alignCrop`: a similarity (rotation, one scale, shift) fitted to the five points by least
//! squares, then the picture sampled bilinearly, black outside it.

use skrynia_parse::pillow::Raster;

/// The side of the aligned face.
pub const SIDE: usize = 112;

/// Where the five points go on the 112 × 112 square, in the detector's order.
pub const TEMPLATE: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

/// A 2 × 3 affine map `[a, b, c, d, e, f]`: (x, y) → (a·x + b·y + c, d·x + e·y + f).
pub type Affine = [f32; 6];

/// The similarity that best moves `src` onto `dst` (least squares, no mirroring).
pub fn similarity(src: &[[f32; 2]; 5], dst: &[[f32; 2]; 5]) -> Affine {
    let n = src.len() as f64;
    let mean = |pts: &[[f32; 2]; 5]| {
        let (sx, sy) = pts.iter().fold((0f64, 0f64), |(x, y), p| {
            (x + f64::from(p[0]), y + f64::from(p[1]))
        });
        (sx / n, sy / n)
    };
    let (msx, msy) = mean(src);
    let (mdx, mdy) = mean(dst);
    let (mut a, mut b, mut norm) = (0f64, 0f64, 0f64);
    for (s, d) in src.iter().zip(dst) {
        let (sx, sy) = (f64::from(s[0]) - msx, f64::from(s[1]) - msy);
        let (dx, dy) = (f64::from(d[0]) - mdx, f64::from(d[1]) - mdy);
        a += sx * dx + sy * dy;
        b += sx * dy - sy * dx;
        norm += sx * sx + sy * sy;
    }
    if norm <= 0.0 {
        return [1.0, 0.0, (mdx - msx) as f32, 0.0, 1.0, (mdy - msy) as f32];
    }
    let (c, s) = (a / norm, b / norm);
    let tx = mdx - (c * msx - s * msy);
    let ty = mdy - (s * msx + c * msy);
    [
        c as f32, -s as f32, tx as f32, s as f32, c as f32, ty as f32,
    ]
}

/// Apply a map to a point.
pub fn apply(m: &Affine, p: [f32; 2]) -> [f32; 2] {
    [
        m[0] * p[0] + m[1] * p[1] + m[2],
        m[3] * p[0] + m[4] * p[1] + m[5],
    ]
}

/// The inverse of a map.
pub fn invert(m: &Affine) -> Affine {
    let det = m[0] * m[4] - m[1] * m[3];
    if det.abs() < 1e-12 {
        return [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    }
    let (a, b, d, e) = (m[4] / det, -m[1] / det, -m[3] / det, m[0] / det);
    [a, b, -(a * m[2] + b * m[5]), d, e, -(d * m[2] + e * m[5])]
}

/// The aligned face (`SIDE` × `SIDE`, RGB) from the picture and the face's five points.
pub fn crop(rgb: &Raster, landmarks: &[[f32; 2]; 5]) -> Raster {
    let inv = invert(&similarity(landmarks, &TEMPLATE));
    let mut out = Raster::new(SIDE, SIDE, 3);
    let (w, h) = (rgb.width as i64, rgb.height as i64);
    let at = |x: i64, y: i64, c: usize| -> f32 {
        if x < 0 || y < 0 || x >= w || y >= h {
            0.0
        } else {
            f32::from(rgb.pixels[((y * w + x) as usize) * 3 + c])
        }
    };
    for v in 0..SIDE {
        for u in 0..SIDE {
            let [x, y] = apply(&inv, [u as f32, v as f32]);
            let (x0, y0) = (x.floor(), y.floor());
            let (fx, fy) = (x - x0, y - y0);
            let (x0, y0) = (x0 as i64, y0 as i64);
            for c in 0..3 {
                let top = at(x0, y0, c) * (1.0 - fx) + at(x0 + 1, y0, c) * fx;
                let bottom = at(x0, y0 + 1, c) * (1.0 - fx) + at(x0 + 1, y0 + 1, c) * fx;
                let value = top * (1.0 - fy) + bottom * fy;
                out.pixels[(v * SIDE + u) * 3 + c] = value.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// How sharp the aligned face is: the variance of its Laplacian in grey (blurred, out-of-focus or tiny
/// upscaled faces score low).
pub fn sharpness(face: &Raster) -> f32 {
    let (w, h) = (face.width, face.height);
    if w < 3 || h < 3 {
        return 0.0;
    }
    let grey: Vec<f32> = face
        .pixels
        .chunks_exact(face.bands)
        .map(|p| {
            if p.len() >= 3 {
                0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2])
            } else {
                f32::from(p[0])
            }
        })
        .collect();
    let mut values = Vec::with_capacity((w - 2) * (h - 2));
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            values.push(grey[i - 1] + grey[i + 1] + grey[i - w] + grey[i + w] - 4.0 * grey[i]);
        }
    }
    let n = values.len() as f64;
    let mean = values.iter().map(|v| f64::from(*v)).sum::<f64>() / n;
    (values
        .iter()
        .map(|v| (f64::from(*v) - mean).powi(2))
        .sum::<f64>()
        / n) as f32
}

/// How far the face is turned to the side: 0 when the nose is between the eyes, about 1 in profile.
pub fn turn(landmarks: &[[f32; 2]; 5]) -> f32 {
    let [l, r, nose, _, _] = landmarks;
    let mid = [(l[0] + r[0]) / 2.0, (l[1] + r[1]) / 2.0];
    let eyes = ((r[0] - l[0]).powi(2) + (r[1] - l[1]).powi(2)).sqrt();
    if eyes <= 1e-3 {
        return 1.0;
    }
    // the nose's distance from the eyes' midline, across the eye line
    let (ex, ey) = ((r[0] - l[0]) / eyes, (r[1] - l[1]) / eyes);
    let across = (nose[0] - mid[0]) * ex + (nose[1] - mid[1]) * ey;
    (2.0 * across.abs() / eyes).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_recovers_a_turn_and_scale() {
        let angle = 0.3f32;
        let (c, s) = (angle.cos() * 2.0, angle.sin() * 2.0);
        let m: Affine = [c, -s, 10.0, s, c, -5.0];
        let src = TEMPLATE;
        let mut dst = [[0f32; 2]; 5];
        for (d, p) in dst.iter_mut().zip(&src) {
            *d = apply(&m, *p);
        }
        let fit = similarity(&src, &dst);
        for (a, b) in fit.iter().zip(&m) {
            assert!((a - b).abs() < 1e-3, "{fit:?} vs {m:?}");
        }
        let back = invert(&fit);
        let p = apply(&back, apply(&fit, [3.0, 4.0]));
        assert!((p[0] - 3.0).abs() < 1e-3 && (p[1] - 4.0).abs() < 1e-3);
    }

    #[test]
    fn crop_puts_the_points_on_the_template() {
        // a picture twice as large, with a dot of colour at each point
        let mut rgb = Raster::new(300, 300, 3);
        let pts: Vec<[f32; 2]> = TEMPLATE
            .iter()
            .map(|p| [p[0] * 2.0 + 20.0, p[1] * 2.0 + 30.0])
            .collect();
        for (n, p) in pts.iter().enumerate() {
            for dy in -2i64..=2 {
                for dx in -2i64..=2 {
                    let (x, y) = ((p[0] as i64 + dx) as usize, (p[1] as i64 + dy) as usize);
                    rgb.pixels[(y * 300 + x) * 3] = 50 * (n as u8 + 1);
                }
            }
        }
        let lm: [[f32; 2]; 5] = [pts[0], pts[1], pts[2], pts[3], pts[4]];
        let face = crop(&rgb, &lm);
        for (n, t) in TEMPLATE.iter().enumerate() {
            let (x, y) = (t[0].round() as usize, t[1].round() as usize);
            assert_eq!(face.pixels[(y * SIDE + x) * 3], 50 * (n as u8 + 1));
        }
    }

    #[test]
    fn turn_and_sharpness() {
        assert!(turn(&TEMPLATE) < 0.05);
        let mut side = TEMPLATE;
        side[2][0] = TEMPLATE[1][0];
        assert!(turn(&side) > 0.9);
        let flat = Raster::new(SIDE, SIDE, 3);
        assert_eq!(sharpness(&flat), 0.0);
        let mut chequer = Raster::new(SIDE, SIDE, 3);
        for (i, px) in chequer.pixels.chunks_exact_mut(3).enumerate() {
            let v = if (i % SIDE + i / SIDE).is_multiple_of(2) {
                255
            } else {
                0
            };
            px.copy_from_slice(&[v, v, v]);
        }
        assert!(sharpness(&chequer) > 1000.0);
    }
}
