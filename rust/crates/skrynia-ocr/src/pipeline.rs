//! A picture in, its lines and words out, through any engine that runs the two models.

use serde_json::{json, Value};
use skrynia_parse::pillow::Raster;

use crate::det::{self, DetConfig};
use crate::geometry::{Pt, Quad};
use crate::rec::{self, Piece};

/// A dense array of numbers with its shape (row-major).
#[derive(Debug, Clone, PartialEq)]
pub struct Tensor {
    pub shape: Vec<usize>,
    pub data: Vec<f32>,
}

/// What runs the models: the ONNX engine ([`crate::onnx`]) in the app, a stand-in in tests.
pub trait Engine {
    /// The name the results are kept under (the model's name and version).
    fn name(&self) -> &str;
    /// The recogniser's classes; the first is the CTC blank.
    fn charset(&self) -> &[String];
    /// The detector: 1 × 3 × H × W in, the text map 1 × 1 × H × W (values 0 … 1) out.
    fn detect(&mut self, input: &Tensor) -> Result<Tensor, String>;
    /// The recogniser: 1 × 3 × H × W in (H = [`Engine::line_height`]), 1 × steps × classes out.
    fn recognize(&mut self, input: &Tensor) -> Result<Tensor, String>;
    /// How high the recogniser wants its lines (48 for PP-OCRv3 and later, unless the model says).
    fn line_height(&self) -> usize {
        rec::HEIGHT
    }
}

/// How a picture is read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Config {
    pub det: DetConfig,
    /// Lines read with less confidence are dropped (they are usually not text).
    pub drop_score: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            det: DetConfig::default(),
            drop_score: 0.5,
        }
    }
}

/// A line of text with its words.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    pub conf: f32,
    pub quad: Quad,
    pub words: Vec<Piece>,
}

/// Everything read on a picture, in reading order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Page {
    pub width: usize,
    pub height: usize,
    pub lines: Vec<Line>,
}

fn height(q: &Quad) -> f32 {
    q[0].dist(q[3]).max(q[1].dist(q[2]))
}

fn centre_y(q: &Quad) -> f32 {
    q.iter().map(|p| p.y).sum::<f32>() / 4.0
}

/// Whether two lines stand on the same row (side by side, not one under the other).
fn same_row(a: &Quad, b: &Quad) -> bool {
    (centre_y(a) - centre_y(b)).abs() < 0.5 * height(a).min(height(b))
}

impl Page {
    /// The text: lines on one row joined by a space, rows by a new line.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for (i, l) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push(if same_row(&self.lines[i - 1].quad, &l.quad) {
                    ' '
                } else {
                    '\n'
                });
            }
            out.push_str(&l.text);
        }
        out
    }

    /// The form kept in `results.data` (step `ocr`): boxes in pixels of the upright picture.
    pub fn to_json(&self) -> Value {
        json!({
            "width": self.width,
            "height": self.height,
            "text": self.text(),
            "lines": lines_json(&self.lines, |p| p),
        })
    }
}

/// Lines with their words as kept in results, every point passed through `place` (a picture inside a
/// document gives its boxes on the page).
pub fn lines_json(lines: &[Line], place: impl Fn(Pt) -> Pt) -> Value {
    let r1 = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
    let r3 = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
    let quad = |q: &Quad| {
        json!(q
            .iter()
            .map(|&p| {
                let p = place(p);
                [r1(p.x), r1(p.y)]
            })
            .collect::<Vec<_>>())
    };
    json!(lines
        .iter()
        .map(|l| json!({
            "text": l.text,
            "conf": r3(l.conf),
            "box": quad(&l.quad),
            "words": l.words.iter().map(|w| json!({
                "text": w.text,
                "conf": r3(w.conf),
                "box": quad(&w.quad),
            })).collect::<Vec<_>>(),
        }))
        .collect::<Vec<_>>())
}

/// Reading order (PaddleOCR's `sorted_boxes`): top to bottom, and left to right among boxes that start at
/// about the same height.
pub fn reading_order(boxes: &mut [(Quad, f32)]) {
    boxes.sort_by(|a, b| {
        a.0[0]
            .y
            .total_cmp(&b.0[0].y)
            .then(a.0[0].x.total_cmp(&b.0[0].x))
    });
    for i in 0..boxes.len().saturating_sub(1) {
        for j in (0..=i).rev() {
            let (a, b) = (&boxes[j].0, &boxes[j + 1].0);
            let near = 10f32.max(0.5 * height(a).min(height(b)));
            if (b[0].y - a[0].y).abs() < near && b[0].x < a[0].x {
                boxes.swap(j, j + 1);
            } else {
                break;
            }
        }
    }
}

fn dims(t: &Tensor) -> Result<(usize, usize), String> {
    match t.shape.as_slice() {
        [.., h, w] if t.data.len() >= h * w => Ok((*w, *h)),
        s => Err(format!("незвичний вихід детектора {s:?}")),
    }
}

/// Read all the text on an upright RGB picture.
pub fn recognize(engine: &mut dyn Engine, rgb: &Raster, cfg: &Config) -> Result<Page, String> {
    let mut page = Page {
        width: rgb.width,
        height: rgb.height,
        lines: Vec::new(),
    };
    if rgb.width < 4 || rgb.height < 4 {
        return Ok(page);
    }
    let input = det::prepare(rgb, &cfg.det);
    let map = engine.detect(&input)?;
    let (mw, mh) = dims(&map)?;
    let mut boxes = det::boxes(
        &map.data[..mw * mh],
        mw,
        mh,
        rgb.width,
        rgb.height,
        &cfg.det,
    );
    reading_order(&mut boxes);
    let charset = engine.charset().to_vec();
    for (q, _) in boxes {
        let Some(crop) = rec::prepare_at(rgb, &q, engine.line_height()) else {
            continue;
        };
        let out = engine.recognize(&crop.tensor)?;
        let (steps, classes) = match out.shape.as_slice() {
            [.., t, c] => (*t, *c),
            s => return Err(format!("незвичний вихід розпізнавача {s:?}")),
        };
        if classes != charset.len() {
            return Err(format!(
                "розпізнавач знає {classes} знаків, а словник моделі — {}",
                charset.len()
            ));
        }
        let chars = rec::decode(&out.data, steps, &charset);
        let (whole, words) = rec::line(&chars, &crop, steps);
        if whole.text.is_empty() || whole.conf < cfg.drop_score {
            continue;
        }
        page.lines.push(Line {
            text: whole.text,
            conf: whole.conf,
            quad: whole.quad,
            words,
        });
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Pt;

    fn q(x0: f32, y0: f32, x1: f32, y1: f32) -> Quad {
        [
            Pt::new(x0, y0),
            Pt::new(x1, y0),
            Pt::new(x1, y1),
            Pt::new(x0, y1),
        ]
    }

    #[test]
    fn lines_read_left_to_right_then_down() {
        let mut b = vec![
            (q(300.0, 100.0, 400.0, 126.0), 0.9),
            (q(10.0, 104.0, 200.0, 132.0), 0.9),
            (q(10.0, 200.0, 200.0, 228.0), 0.9),
        ];
        reading_order(&mut b);
        assert_eq!(b[0].0[0].x, 10.0);
        assert_eq!(b[1].0[0].x, 300.0);
        assert_eq!(b[2].0[0].y, 200.0);
        let line = |quad: Quad, t: &str| Line {
            text: t.into(),
            conf: 0.9,
            quad,
            words: vec![],
        };
        let page = Page {
            width: 500,
            height: 300,
            lines: vec![
                line(b[0].0, "Київ,"),
                line(b[1].0, "вул. Хрещатик"),
                line(b[2].0, "Квиток №12"),
            ],
        };
        assert_eq!(page.text(), "Київ, вул. Хрещатик\nКвиток №12");
        assert_eq!(page.to_json()["lines"][0]["box"][2], json!([200.0, 132.0]));
    }
}
