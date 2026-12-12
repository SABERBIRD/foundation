//! The face models in ONNX Runtime (the same runtime as the text models, loaded from `<data>/інструменти`).
//!
//! Nothing is downloaded here. The explicit setup step places in `<data>/моделі/faces`:
//!
//! - `det.onnx`: a YuNet-type face detector (OpenCV Zoo `face_detection_yunet`, MIT licence);
//! - `rec.onnx`: an SFace-type embedding model (OpenCV Zoo `face_recognition_sface`, Apache 2.0 licence);
//! - `model.json`: `{"name": "…"}`, the name results are kept under, and optionally the levels of the
//!   same-person question for this embedding model (`"sure"`, `"same"`, `"maybe"`, cosine).
//!
//! Without them [`OnnxFaces::load`] says what is missing, and the pictures wait in the queue.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ort::session::Session;
use ort::value::Tensor as OrtTensor;
use serde_json::Value;
use skrynia_ocr::onnx::{runtime, session_for};
use skrynia_ocr::place;
use skrynia_ocr::pipeline::Tensor;
use skrynia_parse::pillow::Raster;

use crate::align::SIDE;
use crate::detect::{self, DetConfig, Face, Heads, STRIDES};
use crate::engine::{normalise, FaceEngine, Levels};

/// Where the setup step puts the face models.
pub fn models_dir(data: &Path) -> PathBuf {
    data.join("моделі").join("faces")
}

/// The files of the face models.
#[derive(Debug, Clone, PartialEq)]
pub struct Models {
    pub det: PathBuf,
    pub rec: PathBuf,
    pub name: String,
    pub levels: Levels,
}

impl Models {
    /// The models the setup step installed, or the names of the files that are missing.
    pub fn locate(data: &Path) -> Result<Models, Vec<String>> {
        let dir = models_dir(data);
        let missing: Vec<String> = ["det.onnx", "rec.onnx"]
            .iter()
            .filter(|f| !dir.join(f).is_file())
            .map(|f| dir.join(f).display().to_string())
            .collect();
        if !missing.is_empty() {
            return Err(missing);
        }
        let json: Value = std::fs::read_to_string(dir.join("model.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let d = Levels::default();
        let level = |k: &str, v: f32| json[k].as_f64().map_or(v, |x| x as f32);
        Ok(Models {
            det: dir.join("det.onnx"),
            rec: dir.join("rec.onnx"),
            name: json["name"].as_str().unwrap_or("yunet+sface").to_string(),
            levels: Levels {
                sure: level("sure", d.sure),
                same: level("same", d.same),
                maybe: level("maybe", d.maybe),
            },
        })
    }
}

/// The detector and the embedding model.
pub struct OnnxFaces {
    det: Session,
    rec: Session,
    fixed: Option<(usize, usize)>,
    name: String,
    levels: Levels,
    pub cfg: DetConfig,
}

impl OnnxFaces {
    /// Load the runtime and the models from the data folder.
    pub fn load(data: &Path) -> Result<Self, String> {
        let models = Models::locate(data).map_err(|m| format!("немає {}", m.join(", ")))?;
        runtime(data)?;
        let det = session_for(&models.det, place::FACES)?;
        // a detector exported with a fixed input (1 × 3 × H × W) gets exactly that size
        let fixed = det
            .inputs
            .first()
            .and_then(|i| i.input_type.tensor_shape())
            .and_then(|s| {
                (s.len() == 4 && s[2] > 0 && s[3] > 0).then(|| (s[3] as usize, s[2] as usize))
            });
        Ok(Self {
            det,
            rec: session_for(&models.rec, place::FACES)?,
            fixed,
            name: models.name,
            levels: models.levels,
            cfg: DetConfig::default(),
        })
    }
}

fn input(t: &Tensor) -> Result<OrtTensor<f32>, String> {
    OrtTensor::from_array((t.shape.clone(), t.data.clone())).map_err(|e| e.to_string())
}

impl FaceEngine for OnnxFaces {
    fn name(&self) -> &str {
        &self.name
    }

    fn detect(&mut self, rgb: &Raster) -> Result<Vec<Face>, String> {
        let p = detect::prepare(rgb, self.fixed, self.cfg.max_side);
        let out = self
            .det
            .run(ort::inputs![input(&p.tensor)?])
            .map_err(|e| e.to_string())?;
        let mut named: HashMap<String, Vec<f32>> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for (name, value) in out.iter() {
            let (_, data) = value
                .try_extract_tensor::<f32>()
                .map_err(|e| e.to_string())?;
            order.push(name.to_string());
            named.insert(name.to_string(), data.to_vec());
        }
        // by name (cls_8, obj_8, bbox_8, kps_8 …); otherwise OpenCV's order: cls, obj, bbox, kps, each 8, 16, 32
        let head = |kind: usize, s: usize, n: usize| -> Option<&Vec<f32>> {
            let key = format!("{}_{s}", ["cls", "obj", "bbox", "kps"][kind]);
            named
                .get(&key)
                .or_else(|| order.get(kind * 3 + n).and_then(|k| named.get(k)))
        };
        let mut heads = Vec::new();
        for (n, s) in STRIDES.iter().enumerate() {
            let (Some(cls), Some(obj), Some(bbox), Some(kps)) = (
                head(0, *s, n),
                head(1, *s, n),
                head(2, *s, n),
                head(3, *s, n),
            ) else {
                return Err("детектор облич не дав потрібних виходів (cls, obj, bbox, kps)".into());
            };
            heads.push(Heads {
                stride: *s,
                cls,
                obj,
                bbox,
                kps,
            });
        }
        detect::decode(
            &heads,
            p.width(),
            p.height(),
            p.scale,
            (rgb.width, rgb.height),
            &self.cfg,
        )
    }

    fn embed(&mut self, face: &Raster) -> Result<Vec<f32>, String> {
        let plane = SIDE * SIDE;
        let mut data = vec![0f32; 3 * plane];
        for (i, px) in face.pixels.chunks_exact(3).enumerate() {
            for c in 0..3 {
                data[c * plane + i] = f32::from(px[c]);
            }
        }
        let t = Tensor {
            shape: vec![1, 3, SIDE, SIDE],
            data,
        };
        let out = self
            .rec
            .run(ort::inputs![input(&t)?])
            .map_err(|e| e.to_string())?;
        let (_, v) = out[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        let mut v = v.to_vec();
        normalise(&mut v);
        Ok(v)
    }

    fn levels(&self) -> Levels {
        self.levels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_models_are_named_and_levels_read() {
        let dir = tempfile::tempdir().unwrap();
        let err = Models::locate(dir.path()).unwrap_err();
        assert_eq!(err.len(), 2);
        let m = models_dir(dir.path());
        std::fs::create_dir_all(&m).unwrap();
        std::fs::write(m.join("det.onnx"), b"x").unwrap();
        std::fs::write(m.join("rec.onnx"), b"x").unwrap();
        std::fs::write(
            m.join("model.json"),
            br#"{"name": "yunet-2023mar+sface-2021dec", "same": 0.4}"#,
        )
        .unwrap();
        let found = Models::locate(dir.path()).unwrap();
        assert_eq!(found.name, "yunet-2023mar+sface-2021dec");
        assert_eq!(found.levels.same, 0.4);
        assert_eq!(found.levels.maybe, 0.3);
    }
}
