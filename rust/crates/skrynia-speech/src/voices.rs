//! Speaker models in ONNX Runtime (the same runtime as the other models): a voice print of a stretch of
//! sound, for telling the voices of a recording apart ([`crate::speakers`]).
//!
//! Nothing is downloaded here. The explicit setup step copies into `<data>/моделі/voices` one model file
//! and `model.json`: `{"name", "model", "same"}`, the name, the file and, if wanted, how alike two prints
//! must be to be one voice (otherwise [`crate::speakers::Options::same`]).
//!
//! The models of the WeSpeaker and 3D-Speaker families (as sherpa-onnx publishes them) are read: they
//! take Kaldi filter-bank features (`[1, frames, 80]`) and give one print. The sherpa-onnx notes in the
//! file say how the sound is scaled (`normalize_samples`) and the features normalised
//! (`feature_normalize_type`). NeMo models want other features and are refused with a clear reason.

use std::path::{Path, PathBuf};

use ort::session::{Session, SessionInputValue};
use ort::value::Tensor as OrtTensor;
use serde_json::Value;
use skrynia_ocr::onnx::{runtime, session_for};
use skrynia_ocr::place;

use crate::fbank::Fbank;
use crate::speakers::VoiceEngine;

/// Where the setup step puts the speaker model.
pub fn voices_dir(data: &Path) -> PathBuf {
    data.join("моделі").join("voices")
}

/// The speaker model the setup step installed.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceModel {
    pub path: PathBuf,
    pub name: String,
    /// How alike two prints must be to be one voice, if the setup step set it.
    pub same: Option<f32>,
}

impl VoiceModel {
    /// The installed model, or the file that is missing.
    pub fn locate(data: &Path) -> Result<VoiceModel, String> {
        let dir = voices_dir(data);
        let json: Value = std::fs::read_to_string(dir.join("model.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let path = dir.join(json["model"].as_str().unwrap_or("voice.onnx"));
        if !path.is_file() {
            return Err(path.display().to_string());
        }
        Ok(VoiceModel {
            path,
            name: json["name"].as_str().unwrap_or("voices").to_string(),
            same: json["same"].as_f64().map(|v| v as f32),
        })
    }
}

/// How the features are normalised over a stretch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Norm {
    Mean,
    MeanAndSpread,
}

/// A speaker model.
pub struct OnnxVoices {
    session: Session,
    fbank: Fbank,
    scale: f32,
    norm: Norm,
    name: String,
}

impl OnnxVoices {
    /// Load the runtime and the model; with how alike prints must be, if the setup step set it.
    pub fn load(data: &Path) -> Result<(Self, Option<f32>), String> {
        let m = VoiceModel::locate(data).map_err(|p| format!("немає {p}"))?;
        runtime(data)?;
        let session = session_for(&m.path, place::VOICES)?;
        let meta = |k: &str| {
            session
                .metadata()
                .ok()
                .and_then(|md| md.custom(k).ok().flatten())
        };
        if meta("framework").is_some_and(|f| f.eq_ignore_ascii_case("nemo")) {
            return Err(
                "модель голосу NeMo чекає інші ознаки звуку; візьміть модель WeSpeaker або 3D-Speaker"
                    .into(),
            );
        }
        let bins = session
            .inputs
            .first()
            .and_then(|i| i.input_type.tensor_shape())
            .and_then(|s| s.last().copied())
            .filter(|b| *b > 0)
            .map_or(80, |b| b as usize);
        let scale = match meta("normalize_samples").as_deref() {
            Some("1") => 1.0,
            _ => 32768.0,
        };
        let norm = match meta("feature_normalize_type").as_deref() {
            Some(t) if t.replace('-', "_") == "per_feature" => Norm::MeanAndSpread,
            _ => Norm::Mean,
        };
        Ok((
            Self {
                session,
                fbank: Fbank::new(bins),
                scale,
                norm,
                name: m.name,
            },
            m.same,
        ))
    }
}

impl VoiceEngine for OnnxVoices {
    fn name(&self) -> &str {
        &self.name
    }

    fn embed(&mut self, samples: &[f32]) -> Result<Vec<f32>, String> {
        let bins = self.fbank.bins;
        let mut f = self.fbank.compute(samples, self.scale, true);
        let frames = f.len() / bins;
        if frames == 0 {
            return Ok(Vec::new());
        }
        if self.norm == Norm::MeanAndSpread {
            for b in 0..bins {
                let var = (0..frames).map(|t| f[t * bins + b].powi(2)).sum::<f32>() / frames as f32;
                let sd = var.sqrt().max(1e-5);
                (0..frames).for_each(|t| f[t * bins + b] /= sd);
            }
        }
        let input =
            OrtTensor::from_array((vec![1usize, frames, bins], f)).map_err(|e| e.to_string())?;
        let name = self.session.inputs[0].name.clone();
        let out = self
            .session
            .run(vec![(name, SessionInputValue::from(input))])
            .map_err(|e| e.to_string())?;
        let (_, first) = out.iter().next().ok_or("модель голосу нічого не дала")?;
        let (_, data) = first
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        Ok(data.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_file_and_its_settings() {
        let dir = tempfile::tempdir().unwrap();
        assert!(VoiceModel::locate(dir.path())
            .unwrap_err()
            .ends_with("voice.onnx"));
        let v = voices_dir(dir.path());
        std::fs::create_dir_all(&v).unwrap();
        std::fs::write(v.join("wespeaker.onnx"), b"x").unwrap();
        std::fs::write(
            v.join("model.json"),
            br#"{"name": "wespeaker-resnet34", "model": "wespeaker.onnx", "same": 0.6}"#,
        )
        .unwrap();
        let m = VoiceModel::locate(dir.path()).unwrap();
        assert_eq!(m.name, "wespeaker-resnet34");
        assert_eq!(m.same, Some(0.6));
    }
}
