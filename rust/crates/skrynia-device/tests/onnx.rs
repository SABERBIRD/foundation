//! The speed test with a real ONNX Runtime: `SKRYNIA_ONNXRUNTIME` names the runtime library (for example
//! the one in Python's `onnxruntime` package). Without it the test says so and passes, unless
//! `SKRYNIA_REQUIRE_ONNXRUNTIME=1`.
#![cfg(feature = "onnx")]

use std::sync::atomic::AtomicBool;

use skrynia_device::{bench, choose, Job, Probe};
use skrynia_ocr::place::Place;

#[test]
fn the_tiny_model_runs_on_the_processor_and_other_places_say_why_not() {
    let Ok(lib) = std::env::var("SKRYNIA_ONNXRUNTIME") else {
        assert!(
            std::env::var("SKRYNIA_REQUIRE_ONNXRUNTIME").as_deref() != Ok("1"),
            "SKRYNIA_ONNXRUNTIME is not set"
        );
        eprintln!("SKRYNIA_ONNXRUNTIME не задано: пробну модель не перевірено");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let tools = data.join("інструменти");
    std::fs::create_dir_all(&tools).unwrap();
    let target = skrynia_ocr::onnx::runtime_path(data);
    std::fs::copy(&lib, &target).unwrap();
    // the providers' shared library beside it, when there is one
    if let Some(parent) = std::path::Path::new(&lib).parent() {
        for e in std::fs::read_dir(parent).unwrap().flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.contains("providers_shared") {
                std::fs::copy(e.path(), tools.join(&n)).unwrap();
            }
        }
    }
    let scratch = data.join(".skrynia").join("device");
    let mut steps = Vec::new();
    let b = bench::run(data, &scratch, &AtomicBool::new(false), |s| steps.push(s.to_string()));
    assert_eq!(steps, bench::STEPS);
    let cpu = b.ms(Place::Cpu).expect("the processor runs the tiny model");
    assert!(cpu > 0.0 && cpu < 2000.0, "{cpu} ms");
    // the CPU-only runtime has no CUDA: that place has a reason, not a time; a Mac is never asked about CUDA
    let cuda = b.onnx.iter().find(|r| r.place == Place::Cuda);
    assert_eq!(cuda.is_none(), cfg!(target_os = "macos"));
    assert!(cuda.is_none_or(|c| c.ms.is_none() && c.error.is_some()), "{cuda:?}");
    assert!(b.onnx_note.is_none());
    assert!(!scratch.join("bench.onnx").exists());
    let p = choose(&Probe::detect(data), Some(&b));
    assert!(p.measured);
    assert_eq!(p.get(Job::Speech).unwrap().place, Place::Cpu);
    eprintln!("{}", b.lines_uk().join("\n"));
}
