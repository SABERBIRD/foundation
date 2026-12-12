//! Where each kind of model runs: the processor, the graphics card through CUDA, or through DirectML.
//!
//! By default ([`Place::Auto`]) a model tries CUDA, then DirectML, then the processor, as ONNX Runtime
//! allows. Once the user has confirmed the device check's choice (`skrynia-device`), the window sets a
//! [`Run`] for each job here before the models load, and a model then runs exactly where it was told: when
//! that fails, loading fails with the reason, and nothing quietly moves to another place.

use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};

/// Where a model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Place {
    /// The graphics card where ONNX Runtime can use it, else the processor (the behaviour before the
    /// device check).
    #[default]
    Auto,
    Cpu,
    Cuda,
    DirectMl,
}

impl Place {
    /// The name kept in files.
    pub fn key(self) -> &'static str {
        match self {
            Place::Auto => "auto",
            Place::Cpu => "cpu",
            Place::Cuda => "cuda",
            Place::DirectMl => "directml",
        }
    }

    pub fn from_key(key: &str) -> Option<Place> {
        Some(match key {
            "auto" => Place::Auto,
            "cpu" => Place::Cpu,
            "cuda" => Place::Cuda,
            "directml" => Place::DirectMl,
            _ => return None,
        })
    }

    /// For the user.
    pub fn uk(self) -> &'static str {
        match self {
            Place::Auto => "як вийде (відеокарта, якщо можна)",
            Place::Cpu => "на процесорі",
            Place::Cuda => "на відеокарті (CUDA)",
            Place::DirectMl => "на відеокарті (DirectML)",
        }
    }

    pub fn gpu(self) -> bool {
        matches!(self, Place::Cuda | Place::DirectMl)
    }
}

/// How the models of one job run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Run {
    pub place: Place,
    /// Processor threads for one model (`None`: as many as ONNX Runtime decides).
    pub threads: Option<usize>,
}

/// The jobs whose models run in ONNX Runtime.
pub const OCR: &str = "ocr";
pub const FACES: &str = "faces";
pub const SPEECH: &str = "speech";
pub const VOICES: &str = "voices";

fn plan() -> &'static RwLock<HashMap<String, Run>> {
    static PLAN: OnceLock<RwLock<HashMap<String, Run>>> = OnceLock::new();
    PLAN.get_or_init(Default::default)
}

/// Set where the models of a job run (before they load; models already loaded keep their place).
pub fn set(job: &str, run: Run) {
    plan()
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(job.to_string(), run);
}

/// Forget every choice (back to [`Place::Auto`]).
pub fn clear() {
    plan().write().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Where the models of a job run.
pub fn get(job: &str) -> Run {
    plan()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(job)
        .copied()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_both_ways_and_unknown_jobs_are_auto() {
        for p in [Place::Auto, Place::Cpu, Place::Cuda, Place::DirectMl] {
            assert_eq!(Place::from_key(p.key()), Some(p));
        }
        assert_eq!(Place::from_key("npu"), None);
        assert_eq!(get("no-such-job").place, Place::Auto);
        set("test-job", Run { place: Place::Cpu, threads: Some(2) });
        assert_eq!(get("test-job").threads, Some(2));
    }
}
