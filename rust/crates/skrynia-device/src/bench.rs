//! Short speed tests on tiny inputs that come with the program (nothing is downloaded): the processor on
//! one thread and on all, decoding a photo, writing and reading the disk under the data folder, and, once
//! the setup step has placed ONNX Runtime, a tiny model (a few convolutions and two matrix products, like
//! the text, face and speech models) on the processor and on each place on the graphics card. The whole
//! test takes a few seconds and can be stopped.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use skrynia_ocr::place::Place;

/// The tiny model of the speed test (input `x`: 1 × 3 × 256 × 256), made by `assets/make_bench.py`.
pub const BENCH_MODEL: &[u8] = include_bytes!("../assets/bench.onnx");
/// An 800 × 600 photo for the decoding test.
pub const BENCH_PHOTO: &[u8] = include_bytes!("../assets/bench.jpg");

/// One place the tiny model was tried in.
#[derive(Debug, Clone, PartialEq)]
pub struct OnnxRun {
    pub place: Place,
    /// Milliseconds for one run (the middle of several), when it ran.
    pub ms: Option<f64>,
    /// Why it did not run there.
    pub error: Option<String>,
}

/// What the speed test measured.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Bench {
    /// Billions of operations a second on matrix work, one thread and all threads.
    pub cpu_one: f64,
    pub cpu_all: f64,
    /// Megapixels a second decoding a JPEG on one thread.
    pub decode_mp_s: f64,
    /// Megabytes a second writing (with a flush to the disk) and reading under the data folder.
    pub disk_write_mb_s: Option<f64>,
    pub disk_read_mb_s: Option<f64>,
    /// The tiny model in each place (empty when ONNX Runtime is not installed yet).
    pub onnx: Vec<OnnxRun>,
    /// Why the model test did not run (no runtime yet), for the user.
    pub onnx_note: Option<String>,
    pub seconds: f64,
}

impl Bench {
    /// Milliseconds of the tiny model in a place, when it ran there.
    pub fn ms(&self, place: Place) -> Option<f64> {
        self.onnx.iter().find(|r| r.place == place).and_then(|r| r.ms)
    }

    /// The fastest place on the graphics card and how many times faster than the processor it is.
    pub fn best_gpu(&self) -> Option<(Place, f64)> {
        let cpu = self.ms(Place::Cpu)?;
        self.onnx
            .iter()
            .filter(|r| r.place.gpu())
            .filter_map(|r| r.ms.map(|ms| (r.place, cpu / ms.max(0.001))))
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }

    pub fn to_json(&self) -> Value {
        json!({
            "cpu_one": round(self.cpu_one), "cpu_all": round(self.cpu_all),
            "decode_mp_s": round(self.decode_mp_s),
            "disk_write_mb_s": self.disk_write_mb_s.map(round),
            "disk_read_mb_s": self.disk_read_mb_s.map(round),
            "onnx": self.onnx.iter().map(|r| json!({
                "place": r.place.key(), "ms": r.ms.map(round), "error": r.error,
            })).collect::<Vec<_>>(),
            "onnx_note": self.onnx_note,
            "seconds": round(self.seconds),
        })
    }

    pub fn from_json(v: &Value) -> Bench {
        Bench {
            cpu_one: v["cpu_one"].as_f64().unwrap_or(0.0),
            cpu_all: v["cpu_all"].as_f64().unwrap_or(0.0),
            decode_mp_s: v["decode_mp_s"].as_f64().unwrap_or(0.0),
            disk_write_mb_s: v["disk_write_mb_s"].as_f64(),
            disk_read_mb_s: v["disk_read_mb_s"].as_f64(),
            onnx: v["onnx"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|r| {
                            Some(OnnxRun {
                                place: Place::from_key(r["place"].as_str()?)?,
                                ms: r["ms"].as_f64(),
                                error: r["error"].as_str().map(str::to_string),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
            onnx_note: v["onnx_note"].as_str().map(str::to_string),
            seconds: v["seconds"].as_f64().unwrap_or(0.0),
        }
    }

    /// For the user, a few lines.
    pub fn lines_uk(&self) -> Vec<String> {
        let mut out = vec![format!(
            "Процесор: {:.1} млрд операцій/с на одному потоці, {:.1} на всіх",
            self.cpu_one, self.cpu_all
        )];
        if self.decode_mp_s > 0.0 {
            out.push(format!("Фото: {:.0} мегапікселів/с", self.decode_mp_s));
        }
        if let (Some(w), Some(r)) = (self.disk_write_mb_s, self.disk_read_mb_s) {
            out.push(format!("Диск: запис {w:.0} МБ/с, читання {r:.0} МБ/с"));
        }
        for r in &self.onnx {
            out.push(match (r.ms, &r.error) {
                (Some(ms), _) => format!("Пробна модель {}: {ms:.1} мс", r.place.uk()),
                (None, Some(e)) => format!("Пробна модель {}: не запустилась ({e})", r.place.uk()),
                (None, None) => format!("Пробна модель {}: не перевірено", r.place.uk()),
            });
        }
        if let Some(n) = &self.onnx_note {
            out.push(n.clone());
        }
        out
    }
}

fn round(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// A step of the test, for the window's progress line.
pub const STEPS: [&str; 4] = ["процесор", "фото", "диск", "пробна модель"];

/// Run the whole test. `scratch` is a folder of the data folder for the disk test's file (removed after);
/// `data` is where ONNX Runtime was placed. `step` gets the name of each step as it starts.
pub fn run(data: &Path, scratch: &Path, stop: &AtomicBool, mut step: impl FnMut(&str)) -> Bench {
    let started = Instant::now();
    let mut b = Bench::default();
    step(STEPS[0]);
    b.cpu_one = matmul_gflops(1, Duration::from_millis(300), stop);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    b.cpu_all = matmul_gflops(threads, Duration::from_millis(300), stop);
    if !stop.load(Ordering::Relaxed) {
        step(STEPS[1]);
        b.decode_mp_s = decode_mp_s(Duration::from_millis(300), stop);
    }
    if !stop.load(Ordering::Relaxed) {
        step(STEPS[2]);
        if let Some((w, r)) = disk(scratch, 16) {
            b.disk_write_mb_s = Some(w);
            b.disk_read_mb_s = Some(r);
        }
    }
    if !stop.load(Ordering::Relaxed) {
        step(STEPS[3]);
        onnx(data, scratch, stop, &mut b);
    }
    b.seconds = started.elapsed().as_secs_f64();
    b
}

/// The places worth trying on this system.
pub fn places() -> Vec<Place> {
    let mut p = vec![Place::Cpu];
    if !cfg!(target_os = "macos") {
        p.push(Place::Cuda);
    }
    if cfg!(windows) {
        p.push(Place::DirectMl);
    }
    p
}

#[cfg(feature = "onnx")]
fn onnx(data: &Path, scratch: &Path, stop: &AtomicBool, b: &mut Bench) {
    if let Err(e) = skrynia_ocr::onnx::runtime(data) {
        b.onnx_note = Some(format!(
            "Пробну модель не запущено: ONNX Runtime ще не встановлено ({e}). Після кроку встановлення перевір ще раз, тоді вибір врахує й відеокарту."
        ));
        return;
    }
    let file = scratch.join("bench.onnx");
    if let Err(e) = std::fs::write(&file, BENCH_MODEL) {
        b.onnx_note = Some(format!("пробну модель не записано: {e}"));
        return;
    }
    for place in places() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        // a broken driver may panic inside the runtime: that place then counts as not working
        let f = file.clone();
        let r = std::thread::spawn(move || time_model(&f, place))
            .join()
            .unwrap_or_else(|_| Err("збій рушія".to_string()));
        b.onnx.push(match r {
            Ok(ms) => OnnxRun { place, ms: Some(ms), error: None },
            Err(e) => OnnxRun { place, ms: None, error: Some(short(&e)) },
        });
    }
    let _ = std::fs::remove_file(&file);
}

#[cfg(not(feature = "onnx"))]
fn onnx(_: &Path, _: &Path, _: &AtomicBool, b: &mut Bench) {
    b.onnx_note = Some("Пробну модель не запущено: ця збірка без ONNX Runtime.".into());
}

/// The first line of an error, not too long for the window.
#[cfg(feature = "onnx")]
fn short(e: &str) -> String {
    let line = e.lines().next().unwrap_or(e).trim();
    // the model file's path is ours, not news for the user
    let line = line.split_once("): ").map_or(line, |(_, rest)| rest);
    if line.chars().count() > 160 {
        format!("{}…", line.chars().take(160).collect::<String>())
    } else {
        line.to_string()
    }
}

/// The middle time of the tiny model in one place, after two warm-up runs.
#[cfg(feature = "onnx")]
fn time_model(file: &Path, place: Place) -> Result<f64, String> {
    use ort::value::Tensor;
    use skrynia_ocr::place::Run;
    let mut s = skrynia_ocr::onnx::session_on(file, Run { place, threads: None })?;
    let input = vec![0.5f32; 3 * 256 * 256];
    let mut once = || -> Result<f64, String> {
        let t = Tensor::from_array(([1usize, 3, 256, 256], input.clone())).map_err(|e| e.to_string())?;
        let at = Instant::now();
        let out = s.run(ort::inputs!["x" => t]).map_err(|e| e.to_string())?;
        let (_, y) = out[0].try_extract_tensor::<f32>().map_err(|e| e.to_string())?;
        if y.len() != 1024 * 64 || !y.iter().all(|v| v.is_finite()) {
            return Err("модель дала неправильну відповідь".into());
        }
        Ok(at.elapsed().as_secs_f64() * 1000.0)
    };
    once()?;
    once()?;
    let budget = Instant::now();
    let mut times = Vec::new();
    while times.len() < 30 && (times.len() < 5 || budget.elapsed() < Duration::from_millis(600)) {
        times.push(once()?);
    }
    times.sort_by(f64::total_cmp);
    Ok(times[times.len() / 2])
}

/// Matrix products (192 × 192) on `threads` threads for about `budget`: billions of operations a second.
pub fn matmul_gflops(threads: usize, budget: Duration, stop: &AtomicBool) -> f64 {
    const N: usize = 192;
    let work = |seed: f32| -> (usize, f64) {
        let a: Vec<f32> = (0..N * N).map(|i| ((i % 17) as f32 + seed) * 0.01).collect();
        let b: Vec<f32> = (0..N * N).map(|i| ((i % 13) as f32 - seed) * 0.01).collect();
        let mut c = vec![0f32; N * N];
        let at = Instant::now();
        let mut rounds = 0;
        while rounds == 0 || (at.elapsed() < budget && !stop.load(Ordering::Relaxed)) {
            c.iter_mut().for_each(|x| *x = 0.0);
            for i in 0..N {
                let row = &mut c[i * N..(i + 1) * N];
                for k in 0..N {
                    let aik = a[i * N + k];
                    let bk = &b[k * N..(k + 1) * N];
                    for (x, y) in row.iter_mut().zip(bk) {
                        *x += aik * y;
                    }
                }
            }
            std::hint::black_box(&c);
            rounds += 1;
        }
        (rounds, at.elapsed().as_secs_f64())
    };
    let results: Vec<(usize, f64)> = std::thread::scope(|s| {
        let handles: Vec<_> = (0..threads.max(1))
            .map(|t| s.spawn(move || work(t as f32)))
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    let ops = 2.0 * (N * N * N) as f64;
    results
        .iter()
        .map(|&(r, secs)| r as f64 * ops / secs.max(1e-9) / 1e9)
        .sum()
}

/// Decoding the bundled photo for about `budget`: megapixels a second.
pub fn decode_mp_s(budget: Duration, stop: &AtomicBool) -> f64 {
    let at = Instant::now();
    let mut pixels = 0f64;
    let mut n = 0;
    while n == 0 || (at.elapsed() < budget && !stop.load(Ordering::Relaxed)) {
        match skrynia_parse::decode::open(BENCH_PHOTO) {
            Ok(p) => pixels += (p.width as f64) * (p.height as f64),
            Err(_) => return 0.0,
        }
        n += 1;
    }
    pixels / 1e6 / at.elapsed().as_secs_f64().max(1e-9)
}

/// Write `mb` megabytes with a flush to the disk, read them back, remove the file: (write, read) MB/s.
pub fn disk(scratch: &Path, mb: usize) -> Option<(f64, f64)> {
    use std::io::{Read, Write};
    std::fs::create_dir_all(scratch).ok()?;
    let file = scratch.join("disk-test.tmp");
    let chunk = vec![0x5au8; 1024 * 1024];
    let at = Instant::now();
    let written = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&file)?;
        for _ in 0..mb {
            f.write_all(&chunk)?;
        }
        f.sync_all()
    })();
    let w = at.elapsed().as_secs_f64();
    let at = Instant::now();
    let read = written.and_then(|_| {
        let mut f = std::fs::File::open(&file)?;
        let mut buf = vec![0u8; 1024 * 1024];
        while f.read(&mut buf)? > 0 {}
        Ok(())
    });
    let r = at.elapsed().as_secs_f64();
    let _ = std::fs::remove_file(&file);
    read.ok()?;
    Some((mb as f64 / w.max(1e-6), mb as f64 / r.max(1e-6)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quick_parts_measure_something() {
        let stop = AtomicBool::new(false);
        assert!(matmul_gflops(1, Duration::from_millis(30), &stop) > 0.0);
        assert!(decode_mp_s(Duration::from_millis(30), &stop) > 0.0);
        let dir = tempfile::tempdir().unwrap();
        let (w, r) = disk(dir.path(), 2).unwrap();
        assert!(w > 0.0 && r > 0.0);
        assert!(!dir.path().join("disk-test.tmp").exists());
    }

    #[test]
    fn best_gpu_compares_with_the_processor() {
        let b = Bench {
            onnx: vec![
                OnnxRun { place: Place::Cpu, ms: Some(20.0), error: None },
                OnnxRun { place: Place::Cuda, ms: None, error: Some("немає cudnn".into()) },
                OnnxRun { place: Place::DirectMl, ms: Some(4.0), error: None },
            ],
            ..Default::default()
        };
        assert_eq!(b.best_gpu(), Some((Place::DirectMl, 5.0)));
        assert_eq!(Bench::from_json(&b.to_json()), b);
    }
}
