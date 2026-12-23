//! What runs the two face models: ONNX Runtime in the app ([`crate::onnx`]), a stand-in in tests.

use skrynia_parse::pillow::Raster;

use crate::detect::Face;

/// How alike two faces' embeddings (cosine) must be for each level of the same-person question, for one
/// embedding model. The defaults are SFace's: OpenCV gives 0.363 as its same-person threshold on LFW.
/// The archive uses them as they are; it does not raise them from random pairs (2026-12-23).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levels {
    /// Almost surely the same person.
    pub sure: f32,
    /// Probably the same person: faces this alike are grouped.
    pub same: f32,
    /// Perhaps: shown as a hint, never grouped.
    pub maybe: f32,
}

impl Default for Levels {
    fn default() -> Self {
        Self {
            sure: 0.5,
            same: 0.363,
            maybe: 0.3,
        }
    }
}

/// The two models.
pub trait FaceEngine {
    /// The name results are kept under (the models' names and versions).
    fn name(&self) -> &str;
    /// The faces in an upright picture, in its pixels.
    fn detect(&mut self, rgb: &Raster) -> Result<Vec<Face>, String>;
    /// The embedding of an aligned face ([`crate::align::SIDE`] square, RGB), unit length.
    fn embed(&mut self, face: &Raster) -> Result<Vec<f32>, String>;
    /// The levels of the same-person question for this embedding model.
    fn levels(&self) -> Levels {
        Levels::default()
    }
}

/// Scale to unit length (a zero vector stays zero).
pub fn normalise(v: &mut [f32]) {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        for x in v.iter_mut() {
            *x /= n;
        }
    }
}
