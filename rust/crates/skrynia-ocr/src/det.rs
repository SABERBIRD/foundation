//! Finding the lines of text: the picture is scaled for the detector, and the detector's map ("how likely
//! is this pixel text") becomes the boxes of the lines, the way PaddleOCR's DB post-processing does it.

use skrynia_parse::pillow::{self, Filter, Raster};

use crate::geometry::{self, Pt, Quad};
use crate::pipeline::Tensor;

/// How the detector is run and its map read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetConfig {
    /// The longer side of the picture given to the detector (larger pictures are scaled down; phone
    /// screenshots keep small text readable at this size).
    pub max_side: usize,
    /// A pixel is text when the map says at least this.
    pub thresh: f32,
    /// A box is kept when the map's mean inside it is at least this.
    pub box_thresh: f32,
    /// How much a box is grown (the detector sees the core of the letters only).
    pub unclip: f32,
    /// Boxes with a shorter side (in map pixels) are noise.
    pub min_size: f32,
    pub max_candidates: usize,
}

impl Default for DetConfig {
    fn default() -> Self {
        Self {
            max_side: 1280,
            thresh: 0.3,
            box_thresh: 0.6,
            unclip: 1.5,
            min_size: 3.0,
            max_candidates: 1000,
        }
    }
}

const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

/// The size the detector gets for a picture: the longer side at most `max_side`, both sides multiples of
/// 32 (at least 32).
pub fn map_size(w: usize, h: usize, max_side: usize) -> (usize, usize) {
    let ratio = if w.max(h) > max_side {
        max_side as f64 / w.max(h) as f64
    } else {
        1.0
    };
    let side = |v: usize| (((v as f64 * ratio) / 32.0).round() as usize * 32).max(32);
    (side(w), side(h))
}

/// The detector's input: the picture scaled, in BGR channel order, normalised as the models were trained
/// (1 × 3 × H × W).
pub fn prepare(rgb: &Raster, cfg: &DetConfig) -> Tensor {
    let (w, h) = map_size(rgb.width, rgb.height, cfg.max_side);
    let scaled = pillow::resize(rgb, (w, h), Filter::Bicubic, None, None);
    let mut data = vec![0f32; 3 * w * h];
    for (i, px) in scaled.pixels.chunks_exact(3).enumerate() {
        // channel 0 is blue: the models were trained on OpenCV's BGR pictures
        for c in 0..3 {
            let v = f32::from(px[2 - c]) / 255.0;
            data[c * w * h + i] = (v - MEAN[c]) / STD[c];
        }
    }
    Tensor {
        shape: vec![1, 3, h, w],
        data,
    }
}

/// The groups of touching text pixels (8 neighbours), each as the list of its pixels.
fn components(bitmap: &[bool], w: usize, h: usize) -> Vec<Vec<Pt>> {
    let mut seen = vec![false; bitmap.len()];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..bitmap.len() {
        if !bitmap[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let mut pts = Vec::new();
        while let Some(i) = stack.pop() {
            let (x, y) = (i % w, i / w);
            pts.push(Pt::new(x as f32, y as f32));
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if bitmap[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        out.push(pts);
    }
    out
}

/// The mean of the map inside a box (`box_score_fast`).
fn score(prob: &[f32], w: usize, h: usize, q: &Quad) -> f32 {
    let xs = q.iter().map(|p| p.x);
    let ys = q.iter().map(|p| p.y);
    let clampi = |v: f32, hi: usize| (v.max(0.0) as usize).min(hi - 1);
    let x0 = clampi(xs.clone().fold(f32::MAX, f32::min).floor(), w);
    let x1 = clampi(xs.fold(f32::MIN, f32::max).ceil(), w);
    let y0 = clampi(ys.clone().fold(f32::MAX, f32::min).floor(), h);
    let y1 = clampi(ys.fold(f32::MIN, f32::max).ceil(), h);
    let (mut sum, mut n) = (0f64, 0usize);
    for y in y0..=y1 {
        for x in x0..=x1 {
            if geometry::inside(q, Pt::new(x as f32, y as f32), 0.5) {
                sum += f64::from(prob[y * w + x]);
                n += 1;
            }
        }
    }
    if n == 0 {
        0.0
    } else {
        (sum / n as f64) as f32
    }
}

/// The boxes of the lines on the original picture (`src_w` × `src_h`), each with its score, from the
/// detector's map (`map_w` × `map_h`, values 0 … 1).
pub fn boxes(
    prob: &[f32],
    map_w: usize,
    map_h: usize,
    src_w: usize,
    src_h: usize,
    cfg: &DetConfig,
) -> Vec<(Quad, f32)> {
    let bitmap: Vec<bool> = prob.iter().map(|&p| p > cfg.thresh).collect();
    let mut out = Vec::new();
    for pts in components(&bitmap, map_w, map_h)
        .into_iter()
        .take(cfg.max_candidates)
    {
        let rect = geometry::min_area_rect(&pts);
        if rect.short_side() < cfg.min_size {
            continue;
        }
        let q = geometry::order(rect.corners());
        let s = score(prob, map_w, map_h, &q);
        if s < cfg.box_thresh {
            continue;
        }
        let d = geometry::area(&q) * cfg.unclip / geometry::perimeter(&q).max(1e-6);
        let grown = rect.grown(d);
        if grown.short_side() < cfg.min_size + 2.0 {
            continue;
        }
        let (sx, sy) = (src_w as f32 / map_w as f32, src_h as f32 / map_h as f32);
        let q = geometry::order(grown.corners()).map(|p| {
            Pt::new(
                (p.x * sx).round().clamp(0.0, src_w as f32),
                (p.y * sy).round().clamp(0.0, src_h as f32),
            )
        });
        out.push((q, s));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_multiples_of_32() {
        assert_eq!(map_size(4032, 3024, 1280), (1280, 960));
        assert_eq!(map_size(1170, 2532, 1280), (576, 1280));
        assert_eq!(map_size(100, 20, 1280), (96, 32));
    }

    #[test]
    fn a_map_with_two_lines_gives_two_boxes() {
        let (w, h) = (64, 32);
        let mut prob = vec![0.0f32; w * h];
        // a line from x 4 to 40, y 4 to 9, and a short one lower down
        for y in 4..10 {
            for x in 4..41 {
                prob[y * w + x] = 0.9;
            }
        }
        for y in 20..25 {
            for x in 10..20 {
                prob[y * w + x] = 0.8;
            }
        }
        // a speck: too small
        prob[30 * w + 60] = 0.9;
        let cfg = DetConfig::default();
        let found = boxes(&prob, w, h, 128, 64, &cfg);
        assert_eq!(found.len(), 2, "{found:?}");
        let (q, s) = found[0];
        assert!(s > 0.85);
        // grown by area × 1.5 / perimeter = 36 × 5 × 1.5 / 82 ≈ 3.3 map pixels, then scaled by 2
        assert!((q[0].x - 2.0 * (4.0 - 3.3)).abs() < 1.5, "{q:?}");
        assert!((q[1].x - 2.0 * (40.0 + 3.3)).abs() < 1.5, "{q:?}");
        assert!(q[0].y < 8.0 && q[3].y > 18.0, "{q:?}");
    }
}
