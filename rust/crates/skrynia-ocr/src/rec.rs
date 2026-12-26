//! Reading one line: the line is cut out of the picture and straightened for the recogniser, and the
//! recogniser's answer (for each step along the line, how likely each character is) becomes the text with
//! the box of every word, the way PaddleOCR's CTC decoding reads it.

use skrynia_parse::pillow::Raster;

use crate::geometry::{Pt, Quad};
use crate::pipeline::Tensor;

/// The height of a line for the recogniser.
pub const HEIGHT: usize = 48;
/// The narrowest input the recogniser gets; shorter lines are padded.
pub const MIN_WIDTH: usize = 320;

/// A line cut out for the recogniser.
#[derive(Debug, Clone)]
pub struct Crop {
    /// 1 × 3 × 48 × `padded`.
    pub tensor: Tensor,
    /// The line's corners on the picture in the order it is read (turned for vertical lines).
    pub quad: Quad,
    /// The width the line takes in the input; the rest is padding.
    pub width: usize,
    pub padded: usize,
}

fn sample(rgb: &Raster, x: f32, y: f32) -> [f32; 3] {
    let (w, h) = (rgb.width as i64, rgb.height as i64);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |xi: i64, yi: i64| {
        let (xi, yi) = (xi.clamp(0, w - 1) as usize, yi.clamp(0, h - 1) as usize);
        let i = (yi * rgb.width + xi) * 3;
        [
            f32::from(rgb.pixels[i]),
            f32::from(rgb.pixels[i + 1]),
            f32::from(rgb.pixels[i + 2]),
        ]
    };
    let (xi, yi) = (x0 as i64, y0 as i64);
    let (a, b, c, d) = (
        at(xi, yi),
        at(xi + 1, yi),
        at(xi, yi + 1),
        at(xi + 1, yi + 1),
    );
    let mut out = [0f32; 3];
    for k in 0..3 {
        let top = a[k] + (b[k] - a[k]) * fx;
        let bottom = c[k] + (d[k] - c[k]) * fx;
        out[k] = top + (bottom - top) * fy;
    }
    out
}

/// Cut a line out of an RGB picture: straightened, turned upright when it is much taller than wide
/// (vertical text), scaled to 48 pixels high and normalised as the recogniser was trained.
pub fn prepare(rgb: &Raster, q: &Quad) -> Option<Crop> {
    prepare_at(rgb, q, HEIGHT)
}

/// [`prepare`] for a recogniser that takes lines `height` pixels high (read from the model).
pub fn prepare_at(rgb: &Raster, q: &Quad, height: usize) -> Option<Crop> {
    let h = height.max(8);
    let mut quad = *q;
    let mut cw = q[0].dist(q[1]).max(q[3].dist(q[2]));
    let mut ch = q[0].dist(q[3]).max(q[1].dist(q[2]));
    if cw < 1.0 || ch < 1.0 || rgb.width == 0 || rgb.height == 0 {
        return None;
    }
    if ch / cw >= 1.5 {
        // read top to bottom: the right edge becomes the top
        quad = [q[1], q[2], q[3], q[0]];
        std::mem::swap(&mut cw, &mut ch);
    }
    let ratio = cw / ch;
    let padded = ((h as f32 * ratio.max(MIN_WIDTH as f32 / h as f32)) as usize).max(1);
    let width = ((h as f32 * ratio).ceil() as usize).clamp(1, padded);
    let mut data = vec![0f32; 3 * h * padded];
    let plane = h * padded;
    for v in 0..h {
        let fv = (v as f32 + 0.5) / h as f32;
        let left = quad[0].lerp(quad[3], fv);
        let right = quad[1].lerp(quad[2], fv);
        for u in 0..width {
            let p = left.lerp(right, (u as f32 + 0.5) / width as f32);
            let px = sample(rgb, p.x - 0.5, p.y - 0.5);
            for c in 0..3 {
                // BGR, as the models were trained
                data[c * plane + v * padded + u] = (px[2 - c] / 255.0 - 0.5) / 0.5;
            }
        }
    }
    Some(Crop {
        tensor: Tensor {
            shape: vec![1, 3, h, padded],
            data,
        },
        quad,
        width,
        padded,
    })
}

/// One character read, with the step of the line where it was seen and how sure the reader is.
#[derive(Debug, Clone, PartialEq)]
pub struct Char {
    pub text: String,
    pub step: usize,
    pub prob: f32,
}

/// The characters of a line (greedy CTC: the likeliest class at each step, repeats and blanks dropped).
/// `charset[0]` is the blank. `probs` is `steps × charset.len()`; scores that are not probabilities are
/// turned into them.
pub fn decode(probs: &[f32], steps: usize, charset: &[String]) -> Vec<Char> {
    let classes = charset.len();
    if classes == 0 || probs.len() < steps * classes {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut last = usize::MAX;
    for t in 0..steps {
        let row = &probs[t * classes..(t + 1) * classes];
        let softmax = row.iter().any(|&p| !(0.0..=1.0).contains(&p));
        let (mut best, mut bp) = (0, f32::MIN);
        for (k, &p) in row.iter().enumerate() {
            if p > bp {
                best = k;
                bp = p;
            }
        }
        let prob = if softmax {
            let sum: f32 = row.iter().map(|&p| (p - bp).exp()).sum();
            1.0 / sum
        } else {
            bp
        };
        if best != 0 && best != last {
            out.push(Char {
                text: charset[best].clone(),
                step: t,
                prob,
            });
        }
        last = best;
    }
    out
}

/// A word (or a whole line) with its box on the picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub text: String,
    pub conf: f32,
    pub quad: Quad,
}

fn mean(v: impl Iterator<Item = f32>) -> f32 {
    let (mut s, mut n) = (0.0, 0);
    for x in v {
        s += x;
        n += 1;
    }
    if n == 0 {
        0.0
    } else {
        s / n as f32
    }
}

/// The part of the line between steps `a` and `b` (inclusive), as a box on the picture.
fn span(crop: &Crop, steps: usize, a: usize, b: usize) -> Quad {
    let x = |t: usize| t as f32 * crop.padded as f32 / steps as f32 / crop.width as f32;
    let (u0, u1) = (x(a).clamp(0.0, 1.0), x(b + 1).clamp(0.0, 1.0));
    let q = &crop.quad;
    let top = |u: f32| q[0].lerp(q[1], u);
    let bottom = |u: f32| q[3].lerp(q[2], u);
    [top(u0), top(u1), bottom(u1), bottom(u0)]
}

/// The line's text and confidence and its words with their boxes.
pub fn line(chars: &[Char], crop: &Crop, steps: usize) -> (Piece, Vec<Piece>) {
    let text: String = chars.iter().map(|c| c.text.as_str()).collect();
    let whole = Piece {
        text: text.trim().to_string(),
        conf: mean(chars.iter().map(|c| c.prob)),
        quad: crop.quad,
    };
    let mut words = Vec::new();
    let mut cur: Vec<&Char> = Vec::new();
    let mut flush = |cur: &mut Vec<&Char>| {
        if let (Some(a), Some(b)) = (cur.first(), cur.last()) {
            words.push(Piece {
                text: cur.iter().map(|c| c.text.as_str()).collect(),
                conf: mean(cur.iter().map(|c| c.prob)),
                quad: span(crop, steps, a.step, b.step),
            });
        }
        cur.clear();
    };
    for c in chars {
        if c.text.trim().is_empty() {
            flush(&mut cur);
        } else {
            cur.push(c);
        }
    }
    flush(&mut cur);
    (whole, words)
}

/// A point's position along a crop, for tests and for drawing.
pub fn along(crop: &Crop, u: f32) -> Pt {
    crop.quad[0].lerp(crop.quad[1], u)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cs(chars: &str) -> Vec<String> {
        std::iter::once("blank".to_string())
            .chain(chars.chars().map(|c| c.to_string()))
            .collect()
    }

    fn onehot(seq: &[usize], classes: usize) -> Vec<f32> {
        let mut v = vec![0.01; seq.len() * classes];
        for (t, &k) in seq.iter().enumerate() {
            v[t * classes + k] = 0.9;
        }
        v
    }

    #[test]
    fn ctc_drops_repeats_and_blanks() {
        let charset = cs("абв ");
        // а а _ б _ б (space) в в
        let seq = [1, 1, 0, 2, 0, 2, 4, 3, 3];
        let chars = decode(&onehot(&seq, charset.len()), seq.len(), &charset);
        let text: String = chars.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(text, "абб в");
        assert_eq!(
            chars.iter().map(|c| c.step).collect::<Vec<_>>(),
            [0, 3, 5, 6, 7]
        );
        assert!((chars[0].prob - 0.9).abs() < 1e-6);
        // raw scores are turned into probabilities
        let logits: Vec<f32> = onehot(&seq, charset.len())
            .iter()
            .map(|p| p * 10.0)
            .collect();
        let chars = decode(&logits, seq.len(), &charset);
        assert_eq!(chars.len(), 5);
        assert!(chars[0].prob > 0.99);
    }

    #[test]
    fn words_get_their_part_of_the_line() {
        // a straight line 200 × 20 at (10, 30)
        let rgb = Raster::new(300, 100, 3);
        let q = [
            Pt::new(10.0, 30.0),
            Pt::new(210.0, 30.0),
            Pt::new(210.0, 50.0),
            Pt::new(10.0, 50.0),
        ];
        let crop = prepare(&rgb, &q).unwrap();
        assert_eq!((crop.width, crop.padded), (480, 480));
        // 60 steps over the 480-wide input: 8 pixels a step, 2.4 picture pixels a step
        let steps = 60;
        let charset = cs("ab ");
        let mut seq = vec![0; steps];
        seq[0] = 1; // a
        seq[9] = 2; // b  (first word: steps 0 … 9)
        seq[12] = 3; // space
        seq[20] = 1; // a
        seq[29] = 1; // a (repeat after a blank: a second a)
        let chars = decode(&onehot(&seq, charset.len()), steps, &charset);
        let (whole, words) = line(&chars, &crop, steps);
        assert_eq!(whole.text, "ab aa");
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "ab");
        assert!((words[0].quad[0].x - 10.0).abs() < 0.01);
        assert!((words[0].quad[1].x - (10.0 + 10.0 * 200.0 / 60.0)).abs() < 0.01);
        assert!((words[1].quad[0].x - (10.0 + 20.0 * 200.0 / 60.0)).abs() < 0.01);
        assert!((words[1].quad[2].y - 50.0).abs() < 0.01);
    }

    #[test]
    fn a_tall_line_is_read_top_to_bottom() {
        let rgb = Raster::new(50, 300, 3);
        let q = [
            Pt::new(10.0, 10.0),
            Pt::new(30.0, 10.0),
            Pt::new(30.0, 210.0),
            Pt::new(10.0, 210.0),
        ];
        let crop = prepare(&rgb, &q).unwrap();
        assert_eq!(crop.quad[0], Pt::new(30.0, 10.0));
        assert_eq!(crop.width, 480);
        assert_eq!(along(&crop, 1.0), Pt::new(30.0, 210.0));
    }

    #[test]
    fn pixels_are_sampled_from_the_line() {
        // a white picture with a black band where the line is
        let mut rgb = Raster::new(100, 40, 3);
        rgb.pixels.fill(255);
        for y in 10..20 {
            for x in 0..100 {
                let i = (y * 100 + x) * 3;
                rgb.pixels[i..i + 3].fill(0);
            }
        }
        let q = [
            Pt::new(0.0, 10.0),
            Pt::new(100.0, 10.0),
            Pt::new(100.0, 20.0),
            Pt::new(0.0, 20.0),
        ];
        let crop = prepare(&rgb, &q).unwrap();
        let t = &crop.tensor;
        // inside the band: black (−1)
        assert_eq!(t.data[24 * crop.padded + 100], -1.0);
        assert_eq!(crop.width, 480);
    }
}
