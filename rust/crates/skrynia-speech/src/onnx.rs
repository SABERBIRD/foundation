//! Whisper-type speech models in ONNX Runtime (the same runtime as the text and face models, loaded from
//! `<data>/інструменти`): the encoder reads a window's spectrogram once, the decoder gives the scores of
//! the next token, keeping what it worked out for the tokens before (`decoder_with_past`) when the model
//! has it.
//!
//! Nothing is downloaded here. The explicit setup step copies into `<data>/моделі/speech`, under their own
//! names (a large model keeps its weights in a `….onnx_data` file beside it, found by that name):
//!
//! - the encoder (`encoder_model.onnx`), the decoder (`decoder_model.onnx`) and, optionally, the decoder
//!   that reuses its past work (`decoder_with_past_model.onnx`; without it each token costs more);
//! - `tokenizer.json`;
//! - `model.json`: `{"name", "encoder", "decoder", "decoder_with_past"}`, the name results are kept under
//!   and the file names.
//!
//! Models with float inputs (`…_quantized`, `…_q4` or the full-precision files) are read; the `_fp16`
//! files want half-precision inputs and the merged decoder a switch input, and are refused with a clear
//! reason.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ort::session::{Session, SessionInputValue};
use ort::tensor::TensorElementType;
use ort::value::{DynValue, Tensor as OrtTensor};
use serde_json::Value;
use skrynia_ocr::onnx::{runtime, session_for};
use skrynia_ocr::place;

use crate::engine::SpeechEngine;
use crate::mel::FRAMES;
use crate::tokens::Tokenizer;

/// Where the setup step puts the speech model.
pub fn models_dir(data: &Path) -> PathBuf {
    data.join("моделі").join("speech")
}

/// The files of the speech model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Models {
    pub encoder: PathBuf,
    pub decoder: PathBuf,
    pub decoder_with_past: Option<PathBuf>,
    pub tokenizer: PathBuf,
    pub name: String,
}

impl Models {
    /// The model the setup step installed, or the names of the files that are missing.
    pub fn locate(data: &Path) -> Result<Models, Vec<String>> {
        let dir = models_dir(data);
        let json: Value = std::fs::read_to_string(dir.join("model.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let file = |k: &str, d: &str| dir.join(json[k].as_str().unwrap_or(d));
        let (encoder, decoder, tokenizer) = (
            file("encoder", "encoder_model.onnx"),
            file("decoder", "decoder_model.onnx"),
            dir.join("tokenizer.json"),
        );
        let missing: Vec<String> = [&encoder, &decoder, &tokenizer]
            .iter()
            .filter(|p| !p.is_file())
            .map(|p| p.display().to_string())
            .collect();
        if !missing.is_empty() {
            return Err(missing);
        }
        let past = file("decoder_with_past", "decoder_with_past_model.onnx");
        Ok(Models {
            encoder,
            decoder,
            decoder_with_past: past.is_file().then_some(past),
            tokenizer,
            name: json["name"].as_str().unwrap_or("whisper").to_string(),
        })
    }
}

/// A Whisper-type model.
pub struct OnnxSpeech {
    encoder: Session,
    decoder: Session,
    with_past: Option<Session>,
    n_mels: usize,
    name: String,
    hidden: Option<DynValue>,
    past: HashMap<String, DynValue>,
    seen: Vec<u32>,
}

fn only_floats(s: &Session, what: &str) -> Result<(), String> {
    for i in &s.inputs {
        if i.name == "use_cache_branch" {
            return Err(format!(
                "{what}: об'єднаний декодер (decoder_model_merged) не підтримується, візьміть decoder_model і decoder_with_past_model"
            ));
        }
        if i.input_type.tensor_type() == Some(TensorElementType::Float16) {
            return Err(format!(
                "{what}: модель чекає половинну точність (float16), візьміть варіант без _fp16"
            ));
        }
    }
    Ok(())
}

impl OnnxSpeech {
    /// Load the runtime, the model and its tokenizer from the data folder.
    pub fn load(data: &Path) -> Result<(Self, Tokenizer), String> {
        let m = Models::locate(data).map_err(|m| format!("немає {}", m.join(", ")))?;
        let tokenizer = std::fs::read_to_string(&m.tokenizer)
            .map_err(|e| format!("{}: {e}", m.tokenizer.display()))
            .and_then(|t| Tokenizer::from_json(&t))?;
        runtime(data)?;
        let encoder = session_for(&m.encoder, place::SPEECH)?;
        only_floats(&encoder, "кодер")?;
        let n_mels = encoder
            .inputs
            .first()
            .and_then(|i| i.input_type.tensor_shape())
            .and_then(|s| (s.len() == 3 && s[1] > 0).then_some(s[1] as usize))
            .unwrap_or(128);
        let decoder = session_for(&m.decoder, place::SPEECH)?;
        only_floats(&decoder, "декодер")?;
        let with_past = match &m.decoder_with_past {
            Some(p) => {
                let s = session_for(p, place::SPEECH)?;
                only_floats(&s, "декодер з минулим")?;
                Some(s)
            }
            None => None,
        };
        Ok((
            Self {
                encoder,
                decoder,
                with_past,
                n_mels,
                name: m.name,
                hidden: None,
                past: HashMap::new(),
                seen: Vec::new(),
            },
            tokenizer,
        ))
    }
}

fn ids(tokens: &[u32]) -> Result<OrtTensor<i64>, String> {
    OrtTensor::from_array((
        vec![1usize, tokens.len()],
        tokens.iter().map(|t| i64::from(*t)).collect::<Vec<_>>(),
    ))
    .map_err(|e| e.to_string())
}

/// What a decoder keeps for its next run, under the names of the next run's inputs.
type Kept = Vec<(String, DynValue)>;

/// Run a decoder over `tokens`; the scores of each, and what it keeps for the next run.
fn run_decoder(
    s: &mut Session,
    tokens: &[u32],
    hidden: &DynValue,
    past: &HashMap<String, DynValue>,
) -> Result<(Vec<Vec<f32>>, Kept), String> {
    let names: Vec<String> = s.inputs.iter().map(|i| i.name.clone()).collect();
    let mut inputs: Vec<(String, SessionInputValue)> = Vec::new();
    for n in names {
        let v: SessionInputValue = match n.as_str() {
            "input_ids" => ids(tokens)?.into(),
            "encoder_hidden_states" => hidden.into(),
            _ => match past.get(&n) {
                Some(v) => v.into(),
                None => return Err(format!("декодер чекає вхід {n}, якого немає")),
            },
        };
        inputs.push((n, v));
    }
    let mut out = s.run(inputs).map_err(|e| e.to_string())?;
    let logits = out.remove("logits").ok_or("декодер не дав logits")?;
    let (shape, data) = logits
        .try_extract_tensor::<f32>()
        .map_err(|e| e.to_string())?;
    let vocab = *shape.last().ok_or("logits без розмірів")? as usize;
    let rows = data.chunks_exact(vocab).map(<[f32]>::to_vec).collect();
    let keys: Vec<String> = out
        .keys()
        .filter(|k| k.starts_with("present"))
        .map(str::to_string)
        .collect();
    let mut kept = Vec::new();
    for k in keys {
        if let Some(v) = out.remove(&k) {
            kept.push((k.replacen("present", "past_key_values", 1), v));
        }
    }
    Ok((rows, kept))
}

impl SpeechEngine for OnnxSpeech {
    fn name(&self) -> &str {
        &self.name
    }

    fn n_mels(&self) -> usize {
        self.n_mels
    }

    fn encode(&mut self, mel: &[f32]) -> Result<(), String> {
        let input = OrtTensor::from_array((vec![1usize, self.n_mels, FRAMES], mel.to_vec()))
            .map_err(|e| e.to_string())?;
        let name = self.encoder.inputs[0].name.clone();
        let mut out = self
            .encoder
            .run(vec![(name, SessionInputValue::from(input))])
            .map_err(|e| e.to_string())?;
        let first = out
            .keys()
            .next()
            .map(str::to_string)
            .ok_or("кодер нічого не дав")?;
        let hidden = out
            .remove("last_hidden_state")
            .or_else(|| out.remove(&first))
            .ok_or("кодер нічого не дав")?;
        self.hidden = Some(hidden);
        self.past.clear();
        self.seen.clear();
        Ok(())
    }

    fn logits(&mut self, tokens: &[u32], from: usize) -> Result<Vec<Vec<f32>>, String> {
        let hidden = self.hidden.as_ref().ok_or("спершу кодер")?;
        let extend = from > 0
            && from == self.seen.len()
            && tokens[..from] == self.seen[..]
            && !self.past.is_empty();
        let rows = match (&mut self.with_past, extend) {
            (Some(s), true) => {
                let (rows, kept) = run_decoder(s, &tokens[from..], hidden, &self.past)?;
                for (k, v) in kept {
                    self.past.insert(k, v);
                }
                rows
            }
            _ => {
                let (mut rows, kept) =
                    run_decoder(&mut self.decoder, tokens, hidden, &HashMap::new())?;
                self.past = kept.into_iter().collect();
                rows.drain(..from.min(rows.len()));
                rows
            }
        };
        self.seen = tokens.to_vec();
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_can_move_to_the_dictation_thread() {
        fn send<T: Send>() {}
        send::<OnnxSpeech>();
    }

    #[test]
    fn missing_files_are_named_and_model_json_read() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Models::locate(dir.path()).unwrap_err().len(), 3);
        let m = models_dir(dir.path());
        std::fs::create_dir_all(&m).unwrap();
        for f in [
            "encoder_model_quantized.onnx",
            "decoder_model_quantized.onnx",
            "tokenizer.json",
        ] {
            std::fs::write(m.join(f), b"x").unwrap();
        }
        std::fs::write(
            m.join("model.json"),
            br#"{"name": "whisper-large-v3-turbo", "encoder": "encoder_model_quantized.onnx", "decoder": "decoder_model_quantized.onnx", "decoder_with_past": "decoder_with_past_model_quantized.onnx"}"#,
        )
        .unwrap();
        let found = Models::locate(dir.path()).unwrap();
        assert_eq!(found.name, "whisper-large-v3-turbo");
        assert!(found.encoder.ends_with("encoder_model_quantized.onnx"));
        assert_eq!(found.decoder_with_past, None);
    }
}
