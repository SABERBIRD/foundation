//! The background job: queue kind `faces`, one picture at a time, each result written through the single
//! writer so the interface never waits on it.
//!
//! A result (`results`, step `faces`, model = the engine's name) is
//! `{"width", "height", "faces": [{"box": [x, y, w, h], "landmarks": [[x, y] × 5], "score", "sharp",
//! "turn", "embedding": [...]}], "small": n}` in the upright picture's pixels; `small` counts faces too small
//! to tell anyone apart. It is derived data: rebuilt from the picture, never leaves the device.
//!
//! A video's frames are taken by ffmpeg ([`skrynia_media::frames`]) and their faces followed through the
//! video: a face joins the track of the same person seen before (similarity at the engine's "same" level,
//! never two faces of one frame), and each track keeps its clearest face. The result has the same form,
//! plus `"kind": "video"`, `"every"`, `"frames_read"`, and for each face `"at"` (the second of the frame its
//! box is in) and `"times"` (every second it was seen), so one person in a clip is one face, not forty.

use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_import::import;
use skrynia_media::frames;
pub use skrynia_ocr::job::Videos;
use skrynia_ocr::job::{upright_rgb, video_duration};
use skrynia_parse::parse::{FACES_PRIORITY, IMAGE_READABLE};
use skrynia_parse::pillow::Raster;
use skrynia_store::queue::{self, ResultMeta, Task};
use skrynia_store::{Pending, Priority, Result, Writer};

use crate::align;
use crate::engine::{normalise, FaceEngine};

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

/// Queue every picture and video that has no faces result yet (after the setup step installed the models, or for an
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
                    "SELECT id FROM files WHERE ((kind='image' AND sniffed IN ({kinds})) OR kind='video') AND trashed_at IS NULL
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
    /// Videos left in the queue because ffmpeg is not set up yet.
    pub waiting: usize,
}

enum Outcome {
    Read(Value),
    Failed(String),
    Engine(String),
    Stopped,
    Waiting,
}

fn embedding(face: &Value) -> Vec<f32> {
    face["embedding"]
        .as_array()
        .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect())
        .unwrap_or_default()
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// How clear a face is, to pick the one a track keeps: large, facing the camera, surely a face.
fn clarity(face: &Value) -> f64 {
    let side = face["box"][2]
        .as_f64()
        .unwrap_or(0.0)
        .min(face["box"][3].as_f64().unwrap_or(0.0));
    side * (1.0 - face["turn"].as_f64().unwrap_or(0.0)) * face["score"].as_f64().unwrap_or(0.0)
}

struct Track {
    /// Indices into the faces seen.
    members: Vec<usize>,
    frames: Vec<usize>,
    /// The sum of the members' embeddings (its direction is the track's face).
    sum: Vec<f32>,
}

/// Follow faces through a video's frames: `seen` is (frame, second, face) in frame order.
fn follow(seen: &[(usize, f64, Value)], same: f32) -> Vec<Value> {
    let mut tracks: Vec<Track> = Vec::new();
    for (i, (frame, _, face)) in seen.iter().enumerate() {
        let e = embedding(face);
        let best = tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.frames.contains(frame))
            .map(|(k, t)| {
                let mut mean = t.sum.clone();
                normalise(&mut mean);
                (k, dot(&mean, &e))
            })
            .filter(|(_, sim)| *sim >= same)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((k, _)) => {
                let t = &mut tracks[k];
                t.members.push(i);
                t.frames.push(*frame);
                for (s, v) in t.sum.iter_mut().zip(&e) {
                    *s += v;
                }
            }
            None => tracks.push(Track {
                members: vec![i],
                frames: vec![*frame],
                sum: e,
            }),
        }
    }
    tracks
        .into_iter()
        .map(|t| {
            let keep = *t
                .members
                .iter()
                .max_by(|a, b| clarity(&seen[**a].2).total_cmp(&clarity(&seen[**b].2)))
                .expect("a track has a face");
            let mut face = seen[keep].2.clone();
            face["at"] = json!(seen[keep].1);
            let mut times: Vec<f64> = t.members.iter().map(|m| seen[*m].1).collect();
            times.dedup();
            face["times"] = json!(times);
            face
        })
        .collect()
}

/// A video: faces in frames spread over it, followed from frame to frame.
fn read_video(
    path: &std::path::Path,
    duration: Option<f64>,
    engine: &mut dyn FaceEngine,
    cfg: &Config,
    videos: &Videos,
    stop: &AtomicBool,
) -> Outcome {
    let taken = match frames::sample(&videos.tools, path, duration, &videos.sampling, stop) {
        Ok(f) => f,
        Err(frames::Error::NoTools) => return Outcome::Waiting,
        Err(frames::Error::Stopped) => return Outcome::Stopped,
        Err(frames::Error::Failed(e)) => {
            return Outcome::Failed(format!("не вдалося взяти кадри з відео: {e}"))
        }
    };
    let (mut seen, mut small, mut size) = (Vec::new(), 0u64, (0usize, 0usize));
    for (k, frame) in taken.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return Outcome::Stopped;
        }
        let Ok(rgb) = upright_rgb(&frame.bmp) else {
            continue;
        };
        size = (rgb.width, rgb.height);
        let found = match describe(engine, &rgb, cfg) {
            Ok(v) => v,
            Err(e) => return Outcome::Engine(e),
        };
        small += found["small"].as_u64().unwrap_or(0);
        for face in found["faces"].as_array().into_iter().flatten() {
            seen.push((k, frame.at, face.clone()));
        }
    }
    let faces = follow(&seen, engine.levels().same);
    Outcome::Read(json!({
        "kind": "video",
        "every": videos.sampling.interval(duration),
        "frames_read": taken.len(),
        "width": size.0,
        "height": size.1,
        "faces": faces,
        "small": small,
    }))
}

fn read_one(
    reader: &Connection,
    fid: &str,
    engine: &mut dyn FaceEngine,
    cfg: &Config,
    videos: &Videos,
    stop: &AtomicBool,
) -> Result<Outcome> {
    let kind: Option<String> = reader
        .query_row("SELECT kind FROM files WHERE id=?", [fid], |r| r.get(0))
        .optional()?;
    let Some(kind) = kind else {
        return Ok(Outcome::Failed("файла немає в архіві".into()));
    };
    let Some(path) = import::file_path(reader, fid)? else {
        return Ok(Outcome::Failed("файла немає в архіві".into()));
    };
    if kind == "video" {
        let duration = video_duration(reader, fid)?;
        return Ok(read_video(&path, duration, engine, cfg, videos, stop));
    }
    let bytes = match std::fs::read(&path) {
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
/// `limit` pictures are done or `stop` is set. Videos wait in the queue: see [`run_queue_with`].
pub fn run_queue(
    writer: &Writer,
    reader: &Connection,
    engine: &mut dyn FaceEngine,
    cfg: &Config,
    limit: Option<usize>,
    stop: &AtomicBool,
    progress: impl FnMut(usize, &str),
) -> Result<Counts> {
    run_queue_with(
        writer,
        reader,
        engine,
        cfg,
        &Videos::default(),
        limit,
        stop,
        progress,
    )
}

/// [`run_queue`], with videos too, their frames taken as `videos` says. Without ffmpeg, videos wait in the
/// queue and are counted in [`Counts::waiting`].
#[allow(clippy::too_many_arguments)]
pub fn run_queue_with(
    writer: &Writer,
    reader: &Connection,
    engine: &mut dyn FaceEngine,
    cfg: &Config,
    videos: &Videos,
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
        match read_one(reader, &file_id, engine, cfg, videos, stop)? {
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
            Outcome::Stopped => {
                writer
                    .submit(Priority::Background, move |con| queue::release(con, id))
                    .wait()?;
                break;
            }
            Outcome::Waiting => {
                writer
                    .submit(Priority::Background, move |con| queue::release(con, id))
                    .wait()?;
                counts.waiting += 1;
                skipped.push(id);
                continue;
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
