//! The background job: queue kind `faces`, one picture at a time, each result written through the single
//! writer so the interface never waits on it.
//!
//! A result (`results`, step `faces`, model = the engine's name) is
//! `{"width", "height", "faces": [{"box": [x, y, w, h], "landmarks": [[x, y] × 5], "score", "sharp",
//! "turn", "embedding": [...]}], "small": n}` in the upright picture's pixels; `small` counts faces too small
//! to tell anyone apart. It is derived data: rebuilt from the picture, never leaves the device.

use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_import::import;
use skrynia_ocr::job::upright_rgb;
use skrynia_parse::parse::{FACES_PRIORITY, IMAGE_READABLE};
use skrynia_parse::pillow::Raster;
use skrynia_store::queue::{self, ResultMeta, Task};
use skrynia_store::{Pending, Priority, Result, Writer};

use crate::align;
use crate::engine::FaceEngine;

/// The queue kind and result step.
pub const KIND: &str = "faces";
/// Bump when the reading changes, so that pictures are read again.
pub const VERSION: i64 = 1;

/// Which faces are kept.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Config {
    /// Faces with a shorter box side (picture pixels) are counted as `small`, not described.
    pub min_side: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self { min_side: 20.0 }
    }
}

fn r(v: f32, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    (f64::from(v) * k).round() / k
}

/// The faces of one upright picture, as kept in the result.
pub fn describe(
    engine: &mut dyn FaceEngine,
    rgb: &Raster,
    cfg: &Config,
) -> std::result::Result<Value, String> {
    let mut found = engine.detect(rgb)?;
    // left to right, then top to bottom: the same picture always gives the same order
    found.sort_by(|a, b| {
        a.bbox[0]
            .total_cmp(&b.bbox[0])
            .then(a.bbox[1].total_cmp(&b.bbox[1]))
    });
    let mut faces = Vec::new();
    let mut small = 0;
    for f in found {
        if f.side() < cfg.min_side {
            small += 1;
            continue;
        }
        let crop = align::crop(rgb, &f.landmarks);
        let embedding = engine.embed(&crop)?;
        faces.push(json!({
            "box": f.bbox.iter().map(|v| r(*v, 1)).collect::<Vec<_>>(),
            "landmarks": f.landmarks.iter().map(|p| [r(p[0], 1), r(p[1], 1)]).collect::<Vec<_>>(),
            "score": r(f.score, 3),
            "sharp": r(align::sharpness(&crop), 1),
            "turn": r(align::turn(&f.landmarks), 2),
            "embedding": embedding.iter().map(|v| r(*v, 5)).collect::<Vec<_>>(),
        }));
    }
    Ok(json!({
        "width": rgb.width,
        "height": rgb.height,
        "faces": faces,
        "small": small,
    }))
}

/// Queue every picture that has no faces result yet (after the setup step installed the models, or for an
/// archive the Python app filled). Returns how many were queued.
pub fn queue_all(writer: &Writer) -> Result<usize> {
    writer
        .submit(Priority::Background, |con| {
            let kinds = IMAGE_READABLE
                .iter()
                .map(|k| format!("'{k}'"))
                .collect::<Vec<_>>()
                .join(",");
            let ids: Vec<String> = {
                let mut st = con.prepare(&format!(
                    "SELECT id FROM files WHERE kind='image' AND sniffed IN ({kinds}) AND trashed_at IS NULL
                     AND NOT EXISTS (SELECT 1 FROM results r WHERE r.file_id=files.id AND r.step=? AND r.version>=?)"
                ))?;
                let rows = st
                    .query_map(params![KIND, VERSION], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                rows
            };
            for id in &ids {
                queue::enqueue(con, KIND, id, None, FACES_PRIORITY)?;
            }
            Ok(ids.len())
        })
        .wait()
}

/// The user opened this picture: its faces are found first.
pub fn hurry(writer: &Writer, fid: &str) -> Pending<()> {
    let fid = fid.to_string();
    writer.submit(Priority::User, move |con| {
        queue::enqueue(con, KIND, &fid, None, 0)
    })
}

/// What a run of the queue did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// Pictures with at least one face described.
    pub with_faces: usize,
    /// Pictures with none.
    pub without: usize,
    /// Faces described in all.
    pub faces: usize,
    /// Pictures that could not be opened (the task keeps the reason).
    pub failed: usize,
    /// The models themselves failed: the run stopped and the picture went back to the queue.
    pub engine_error: Option<String>,
}

enum Outcome {
    Read(Value),
    Failed(String),
    Engine(String),
}

fn read_one(
    reader: &Connection,
    fid: &str,
    engine: &mut dyn FaceEngine,
    cfg: &Config,
) -> Result<Outcome> {
    let exists: Option<String> = reader
        .query_row("SELECT id FROM files WHERE id=?", [fid], |r| r.get(0))
        .optional()?;
    if exists.is_none() {
        return Ok(Outcome::Failed("файла немає в архіві".into()));
    }
    let bytes = match import::file_path(reader, fid)?
        .ok_or_else(|| "файла немає в архіві".to_string())
        .and_then(|p| std::fs::read(p).map_err(|e| e.to_string()))
    {
        Ok(b) => b,
        Err(e) => return Ok(Outcome::Failed(format!("не вдалося відкрити файл: {e}"))),
    };
    let rgb = match upright_rgb(&bytes) {
        Ok(r) => r,
        Err(e) => {
            return Ok(Outcome::Failed(format!(
                "не вдалося відкрити зображення: {e}"
            )))
        }
    };
    Ok(match describe(engine, &rgb, cfg) {
        Ok(v) => Outcome::Read(v),
        Err(e) => Outcome::Engine(e),
    })
}

/// Find and describe the faces of the pictures in the queue, one at a time, until the queue is empty,
/// `limit` pictures are done or `stop` is set.
pub fn run_queue(
    writer: &Writer,
    reader: &Connection,
    engine: &mut dyn FaceEngine,
    cfg: &Config,
    limit: Option<usize>,
    stop: &AtomicBool,
    mut progress: impl FnMut(usize, &str),
) -> Result<Counts> {
    let mut counts = Counts::default();
    let mut n = 0;
    writer
        .submit(Priority::Background, queue::requeue_stale)
        .wait()?;
    let mut skipped: Vec<i64> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        let next = queue::queued(reader, KIND)?
            .into_iter()
            .find(|t| !skipped.contains(&t.id));
        let Some(Task { id, file_id }) = next else {
            break;
        };
        if !writer
            .submit(Priority::Background, move |con| queue::start(con, id))
            .wait()?
        {
            skipped.push(id);
            continue;
        }
        match read_one(reader, &file_id, engine, cfg)? {
            Outcome::Read(data) => {
                let found = data["faces"].as_array().map_or(0, Vec::len);
                counts.faces += found;
                if found > 0 {
                    counts.with_faces += 1;
                } else {
                    counts.without += 1;
                }
                let (fid, model) = (file_id.clone(), engine.name().to_string());
                writer
                    .submit(Priority::Background, move |con| {
                        queue::save_result(
                            con,
                            &fid,
                            KIND,
                            &model,
                            &data,
                            &ResultMeta {
                                version: VERSION,
                                ..Default::default()
                            },
                        )?;
                        queue::finish(con, id)
                    })
                    .wait()?;
            }
            Outcome::Failed(msg) => {
                counts.failed += 1;
                writer
                    .submit(Priority::Background, move |con| queue::fail(con, id, &msg))
                    .wait()?;
            }
            Outcome::Engine(e) => {
                writer
                    .submit(Priority::Background, move |con| queue::release(con, id))
                    .wait()?;
                counts.engine_error = Some(e);
                break;
            }
        }
        n += 1;
        progress(n, &file_id);
        if limit.is_some_and(|l| n >= l) {
            break;
        }
    }
    Ok(counts)
}
