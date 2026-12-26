//! Finding faces with a YuNet-type detector (OpenCV Zoo, `face_detection_yunet`, MIT licence), decoded the
//! way OpenCV's `FaceDetectorYN` does it.
//!
//! The detector gets the picture in BGR order, values 0 … 255, no normalisation, padded with black to its
//! input size. For each stride (8, 16, 32) it gives four heads over the grid of that stride, rows first:
//! `cls` and `obj` (one value per cell), `bbox` (4) and `kps` (10). A cell's score is
//! `sqrt(clamp(cls) × clamp(obj))`; the box is centred at `(col + bbox₀, row + bbox₁) × stride` with size
//! `exp(bbox₂, bbox₃) × stride`; the points are `(col + kpsₓ, row + kpsᵧ) × stride`. The five points are, in
//! picture order: the eye on the left of the picture, the eye on the right, the nose tip, the mouth corner on
//! the left, the mouth corner on the right (the same order as the embedding model's template).

use skrynia_ocr::pipeline::Tensor;
use skrynia_parse::pillow::{self, Filter, Raster};

/// The strides of the detector's heads.
pub const STRIDES: [usize; 3] = [8, 16, 32];

/// One face found, in the picture's pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    /// Left, top, width, height.
    pub bbox: [f32; 4],
    /// Eye (picture left), eye (picture right), nose tip, mouth corner (left), mouth corner (right).
    pub landmarks: [[f32; 2]; 5],
    pub score: f32,
}

impl Face {
    /// The shorter side of the box.
    pub fn side(&self) -> f32 {
        self.bbox[2].min(self.bbox[3])
    }
}

/// How the detector is run and its heads read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetConfig {
    /// The longer side given to a detector that takes any size (one with a fixed input gets that size).
    pub max_side: usize,
    /// Faces with a lower score are dropped (OpenCV's default is 0.9; lower finds more faces in old photos,
    /// and a wrong face only costs a proposal the user rejects).
    pub score: f32,
    /// Overlapping boxes above this intersection over union are one face.
    pub nms: f32,
    /// At most this many faces in one picture.
    pub top_k: usize,
}

impl Default for DetConfig {
    fn default() -> Self {
        Self {
            max_side: 640,
            score: 0.6,
            nms: 0.3,
            top_k: 200,
        }
    }
}

/// The detector's input and how it relates to the picture: input pixels = picture pixels × `scale`.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub tensor: Tensor,
    pub scale: f32,
}

impl Prepared {
    pub fn width(&self) -> usize {
        self.tensor.shape[3]
    }
    pub fn height(&self) -> usize {
        self.tensor.shape[2]
    }
}

/// The input for a picture: scaled to fit (a fixed input size, or the longer side at most `max_side`, sides
/// rounded up to multiples of 32), BGR, 0 … 255, the rest black (1 × 3 × H × W).
pub fn prepare(rgb: &Raster, fixed: Option<(usize, usize)>, max_side: usize) -> Prepared {
    let (w, h) = (rgb.width.max(1) as f32, rgb.height.max(1) as f32);
    let (tw, th, scale) = match fixed {
        Some((fw, fh)) => (fw, fh, (fw as f32 / w).min(fh as f32 / h)),
        None => {
            let scale = (max_side as f32 / w.max(h)).min(1.0);
            let up = |v: f32| (((v * scale).round() as usize).div_ceil(32) * 32).max(32);
            (up(w), up(h), scale)
        }
    };
    let sw = ((w * scale).round() as usize).clamp(1, tw);
    let sh = ((h * scale).round() as usize).clamp(1, th);
    let scaled = if (sw, sh) == (rgb.width, rgb.height) {
        rgb.clone()
    } else {
        pillow::resize(rgb, (sw, sh), Filter::Bicubic, None, None)
    };
    let plane = tw * th;
    let mut data = vec![0f32; 3 * plane];
    for y in 0..sh {
        for x in 0..sw {
            let px = &scaled.pixels[(y * sw + x) * 3..][..3];
            for c in 0..3 {
                data[c * plane + y * tw + x] = f32::from(px[2 - c]);
            }
        }
    }
    Prepared {
        tensor: Tensor {
            shape: vec![1, 3, th, tw],
            data,
        },
        scale: sw as f32 / w,
    }
}

/// The four heads of one stride, flattened (`cls`, `obj`: one value a cell; `bbox`: 4; `kps`: 10).
#[derive(Debug, Clone, Copy)]
pub struct Heads<'a> {
    pub stride: usize,
    pub cls: &'a [f32],
    pub obj: &'a [f32],
    pub bbox: &'a [f32],
    pub kps: &'a [f32],
}

fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    let inter = (x1 - x0).max(0.0) * (y1 - y0).max(0.0);
    let union = a[2] * a[3] + b[2] * b[3] - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// Intersection over union of two boxes (left, top, width, height).
pub fn overlap(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    iou(a, b)
}

/// The faces in the picture from the detector's heads (`input_w` × `input_h` input, `scale` from
/// [`prepare`]), best first, overlapping ones merged, boxes kept inside the picture (`width` × `height`).
pub fn decode(
    heads: &[Heads],
    input_w: usize,
    input_h: usize,
    scale: f32,
    (width, height): (usize, usize),
    cfg: &DetConfig,
) -> Result<Vec<Face>, String> {
    let mut found = Vec::new();
    for h in heads {
        let s = h.stride as f32;
        let (cols, rows) = (input_w / h.stride, input_h / h.stride);
        let cells = cols * rows;
        if h.cls.len() < cells
            || h.obj.len() < cells
            || h.bbox.len() < cells * 4
            || h.kps.len() < cells * 10
        {
            return Err(format!(
                "детектор облич дав {} клітинок для кроку {}, а очікувалось {cells}",
                h.cls.len(),
                h.stride
            ));
        }
        for r in 0..rows {
            for c in 0..cols {
                let i = r * cols + c;
                let score = (h.cls[i].clamp(0.0, 1.0) * h.obj[i].clamp(0.0, 1.0)).sqrt();
                if score < cfg.score || !score.is_finite() {
                    continue;
                }
                let b = &h.bbox[i * 4..][..4];
                let (cx, cy) = ((c as f32 + b[0]) * s, (r as f32 + b[1]) * s);
                let (bw, bh) = (b[2].exp() * s, b[3].exp() * s);
                let k = &h.kps[i * 10..][..10];
                let mut landmarks = [[0f32; 2]; 5];
                for (n, p) in landmarks.iter_mut().enumerate() {
                    *p = [
                        (c as f32 + k[2 * n]) * s / scale,
                        (r as f32 + k[2 * n + 1]) * s / scale,
                    ];
                }
                found.push(Face {
                    bbox: [
                        (cx - bw / 2.0) / scale,
                        (cy - bh / 2.0) / scale,
                        bw / scale,
                        bh / scale,
                    ],
                    landmarks,
                    score,
                });
            }
        }
    }
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Face> = Vec::new();
    for f in found {
        if kept.len() >= cfg.top_k {
            break;
        }
        if kept.iter().all(|k| iou(&k.bbox, &f.bbox) <= cfg.nms) {
            kept.push(f);
        }
    }
    let (w, h) = (width as f32, height as f32);
    for f in &mut kept {
        let x0 = f.bbox[0].clamp(0.0, w);
        let y0 = f.bbox[1].clamp(0.0, h);
        let x1 = (f.bbox[0] + f.bbox[2]).clamp(0.0, w);
        let y1 = (f.bbox[1] + f.bbox[3]).clamp(0.0, h);
        f.bbox = [x0, y0, x1 - x0, y1 - y0];
    }
    kept.retain(|f| f.bbox[2] > 0.0 && f.bbox[3] > 0.0);
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_bgr_and_padded() {
        let mut rgb = Raster::new(40, 20, 3);
        for px in rgb.pixels.chunks_exact_mut(3) {
            px.copy_from_slice(&[10, 20, 30]);
        }
        let p = prepare(&rgb, None, 640);
        assert_eq!(p.tensor.shape, vec![1, 3, 32, 64]);
        assert_eq!(p.scale, 1.0);
        let plane = 32 * 64;
        assert_eq!(p.tensor.data[0], 30.0); // blue first
        assert_eq!(p.tensor.data[2 * plane], 10.0);
        assert_eq!(p.tensor.data[63], 0.0); // padding
        let fixed = prepare(&rgb, Some((80, 80)), 640);
        assert_eq!(fixed.tensor.shape, vec![1, 3, 80, 80]);
        assert_eq!(fixed.scale, 2.0);
    }

    #[test]
    fn heads_become_faces_in_picture_pixels() {
        // a 64 × 64 input: one strong cell at stride 16, row 1, column 2
        let (iw, ih) = (64, 64);
        let mut owned = Vec::new();
        for s in STRIDES {
            let cells = (iw / s) * (ih / s);
            owned.push((
                s,
                vec![0f32; cells],
                vec![0f32; cells],
                vec![0f32; cells * 4],
                vec![0f32; cells * 10],
            ));
        }
        let (_, cls, obj, bbox, kps) = &mut owned[1];
        let i = 4 + 2;
        cls[i] = 0.9;
        obj[i] = 1.2; // clamped to 1
        bbox[i * 4..i * 4 + 4].copy_from_slice(&[0.5, 0.5, 0.0, (2f32).ln()]);
        for n in 0..5 {
            kps[i * 10 + 2 * n] = 0.1 * n as f32;
            kps[i * 10 + 2 * n + 1] = 0.2;
        }
        // a weaker overlapping one next to it is merged away
        cls[i + 1] = 0.7;
        obj[i + 1] = 0.7;
        bbox[(i + 1) * 4..(i + 1) * 4 + 4].copy_from_slice(&[-0.4, 0.5, 0.0, (2f32).ln()]);
        let heads: Vec<Heads> = owned
            .iter()
            .map(|(s, c, o, b, k)| Heads {
                stride: *s,
                cls: c,
                obj: o,
                bbox: b,
                kps: k,
            })
            .collect();
        let faces = decode(&heads, iw, ih, 0.5, (200, 200), &DetConfig::default()).unwrap();
        assert_eq!(faces.len(), 1);
        let f = &faces[0];
        assert!((f.score - 0.9f32.sqrt()).abs() < 1e-6);
        // centre (2.5, 1.5) × 16 = (40, 24), size 16 × 32, then ÷ 0.5
        assert_eq!(f.bbox, [64.0, 16.0, 32.0, 64.0]);
        assert_eq!(f.landmarks[0], [64.0, 38.4]);
        assert!((f.landmarks[4][0] - (2.4 * 32.0)).abs() < 1e-4);
    }

    #[test]
    fn wrong_head_size_is_an_error() {
        let z = vec![0f32; 3];
        let h = Heads {
            stride: 8,
            cls: &z,
            obj: &z,
            bbox: &z,
            kps: &z,
        };
        assert!(decode(&[h], 64, 64, 1.0, (64, 64), &DetConfig::default()).is_err());
    }
}
