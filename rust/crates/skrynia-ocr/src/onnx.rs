//! The engine for ONNX text models (PP-OCR detector and recogniser), run by ONNX Runtime on the graphics
//! card where it can (CUDA, DirectML on Windows) and on the processor otherwise.
//!
//! Nothing is downloaded here or at build time. The explicit setup step places:
//!
//! - the runtime library in `<data>/інструменти` (`onnxruntime.dll`, `libonnxruntime.so`,
//!   `libonnxruntime.dylib`);
//! - the models in `<data>/моделі/ocr`: `det.onnx`, `rec.onnx`, the recogniser's alphabet `dict.txt` (one
//!   character a line) and `model.json` (`{"name": "…"}`, the name results are kept under).
//!
//! Without them [`OnnxEngine::load`] says what is missing, and the pictures wait in the queue.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use ort::execution_providers::{CUDAExecutionProvider, DirectMLExecutionProvider};
use ort::session::Session;
use ort::value::Tensor as OrtTensor;

use crate::pipeline::{Engine, Tensor};
use crate::place::{self, Place, Run};

/// Where the setup step puts the text models.
pub fn models_dir(data: &Path) -> PathBuf {
    data.join("моделі").join("ocr")
}

/// The runtime library, where the setup step puts it.
pub fn runtime_path(data: &Path) -> PathBuf {
    let name = if cfg!(windows) {
        "onnxruntime.dll"
    } else if cfg!(target_os = "macos") {
        "libonnxruntime.dylib"
    } else {
        "libonnxruntime.so"
    };
    data.join("інструменти").join(name)
}

/// The files of the text models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Models {
    pub det: PathBuf,
    pub rec: PathBuf,
    pub dict: PathBuf,
    pub name: String,
}

impl Models {
    /// The models the setup step installed, or the names of the files that are missing.
    pub fn locate(data: &Path) -> Result<Models, Vec<String>> {
        let dir = models_dir(data);
        let need = ["det.onnx", "rec.onnx", "dict.txt"];
        let missing: Vec<String> = need
            .iter()
            .filter(|f| !dir.join(f).is_file())
            .map(|f| dir.join(f).display().to_string())
            .collect();
        if !missing.is_empty() {
            return Err(missing);
        }
        let name = std::fs::read_to_string(dir.join("model.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v["name"].as_str().map(str::to_string))
            .unwrap_or_else(|| "ppocr".to_string());
        Ok(Models {
            det: dir.join("det.onnx"),
            rec: dir.join("rec.onnx"),
            dict: dir.join("dict.txt"),
            name,
        })
    }
}

/// The recogniser's classes from its alphabet file: the CTC blank, the characters, then the space.
pub fn charset(dict: &str) -> Vec<String> {
    std::iter::once("blank".to_string())
        .chain(
            dict.lines()
                .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
                .filter(|l| !l.is_empty()),
        )
        .chain(std::iter::once(" ".to_string()))
        .collect()
}

static RUNTIME: OnceLock<()> = OnceLock::new();

/// Load ONNX Runtime from the data folder, once per process (the face models share it).
///
/// The library is opened here, not on the first model: `ort` panics when the file is not a library it
/// can load (a broken download, another version), and a panic on the background thread would stop all
/// the work without a word. Here it becomes a plain error the window can show. A failure is not kept, so
/// a later call tries again.
pub fn runtime(data: &Path) -> Result<(), String> {
    if RUNTIME.get().is_some() {
        return Ok(());
    }
    let lib = runtime_path(data);
    if !lib.is_file() {
        return Err(format!("немає {}", lib.display()));
    }
    let path = lib.display().to_string();
    let loaded = std::panic::catch_unwind(move || {
        let committed = ort::init_from(path).with_name("skrynia").commit().map(|_| ());
        // opening the library and checking its version happen on the first use of the API
        let _ = ort::api();
        committed
    });
    match loaded {
        Ok(Ok(())) => {
            let _ = RUNTIME.set(());
            Ok(())
        }
        Ok(Err(e)) => Err(format!("{RUNTIME_BROKEN} ({e})")),
        Err(panic) => {
            let why = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            Err(format!("{RUNTIME_BROKEN} ({why})"))
        }
    }
}

/// The start of the error when the runtime library cannot be opened (the window recognises it).
pub const RUNTIME_BROKEN: &str = "ONNX Runtime не відкривається";

/// A model on the graphics card where it can run there (CUDA, then DirectML), else on the processor.
pub fn session(path: &Path) -> Result<Session, String> {
    session_on(path, Run::default())
}

/// A model of one job (`crate::place::OCR`, …), where the user's confirmed choice says it runs.
pub fn session_for(path: &Path, job: &str) -> Result<Session, String> {
    session_on(path, place::get(job))
}

/// A model in a given place. [`Place::Auto`] tries the graphics card, then the processor; any other place
/// is that place only, and loading fails with the reason when it cannot run there.
pub fn session_on(path: &Path, run: Run) -> Result<Session, String> {
    let builder = Session::builder().and_then(|b| match run.threads {
        Some(n) => b.with_intra_threads(n.max(1)),
        None => Ok(b),
    });
    let builder = match run.place {
        Place::Cpu => builder,
        Place::Auto => builder.and_then(|b| {
            b.with_execution_providers([
                CUDAExecutionProvider::default().build(),
                DirectMLExecutionProvider::default().build(),
            ])
        }),
        Place::Cuda => builder.and_then(|b| {
            b.with_execution_providers([CUDAExecutionProvider::default()
                .build()
                .error_on_failure()])
        }),
        Place::DirectMl => builder.and_then(|b| {
            b.with_execution_providers([DirectMLExecutionProvider::default()
                .build()
                .error_on_failure()])
        }),
    };
    builder
        // DirectML needs these; they cost nothing measurable elsewhere
        .and_then(|b| b.with_memory_pattern(false))
        .and_then(|b| b.with_parallel_execution(false))
        .and_then(|b| b.commit_from_file(path))
        .map_err(|e| match run.place {
            Place::Cuda | Place::DirectMl => {
                format!("{} ({}): {e}", path.display(), run.place.uk())
            }
            _ => format!("{}: {e}", path.display()),
        })
}

/// The two models in ONNX Runtime.
pub struct OnnxEngine {
    det: Session,
    rec: Session,
    charset: Vec<String>,
    name: String,
    line_height: usize,
}

impl OnnxEngine {
    /// Load the runtime and the models from the data folder.
    pub fn load(data: &Path) -> Result<Self, String> {
        let models = Models::locate(data).map_err(|m| format!("немає {}", m.join(", ")))?;
        runtime(data)?;
        let dict = std::fs::read_to_string(&models.dict).map_err(|e| e.to_string())?;
        let rec = session_for(&models.rec, place::OCR)?;
        // the line height the recogniser was exported with (1 × 3 × H × W); model.json may say it too
        let from_model = rec
            .inputs
            .first()
            .and_then(|i| i.input_type.tensor_shape())
            .and_then(|s| (s.len() == 4 && s[2] > 0).then(|| s[2] as usize));
        let from_json = std::fs::read_to_string(models.dict.with_file_name("model.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v["line_height"].as_u64())
            .map(|h| h as usize);
        Ok(Self {
            det: session_for(&models.det, place::OCR)?,
            rec,
            charset: charset(&dict),
            name: models.name,
            line_height: from_json.or(from_model).unwrap_or(crate::rec::HEIGHT),
        })
    }
}

fn run(s: &mut Session, input: &Tensor) -> Result<Tensor, String> {
    let t = OrtTensor::from_array((input.shape.clone(), input.data.clone()))
        .map_err(|e| e.to_string())?;
    let out = s.run(ort::inputs![t]).map_err(|e| e.to_string())?;
    let (shape, data) = out[0]
        .try_extract_tensor::<f32>()
        .map_err(|e| e.to_string())?;
    Ok(Tensor {
        shape: shape.iter().map(|&d| d.max(0) as usize).collect(),
        data: data.to_vec(),
    })
}

impl Engine for OnnxEngine {
    fn name(&self) -> &str {
        &self.name
    }
    fn charset(&self) -> &[String] {
        &self.charset
    }
    fn detect(&mut self, input: &Tensor) -> Result<Tensor, String> {
        run(&mut self.det, input)
    }
    fn recognize(&mut self, input: &Tensor) -> Result<Tensor, String> {
        run(&mut self.rec, input)
    }
    fn line_height(&self) -> usize {
        self.line_height
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alphabet_gets_blank_and_space() {
        let c = charset("а\r\nб\nі\n");
        assert_eq!(c, ["blank", "а", "б", "і", " "]);
    }

    #[test]
    fn missing_models_are_named() {
        let dir = tempfile::tempdir().unwrap();
        let err = Models::locate(dir.path()).unwrap_err();
        assert_eq!(err.len(), 3);
        assert!(OnnxEngine::load(dir.path()).is_err());
    }
}
