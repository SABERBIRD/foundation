//! The background job: queue kind `ocr`, one picture or document at a time, each result written through the single
//! writer so the interface never waits on it.
//!
//! What a result changes, in one write:
//!
//! - `results` (step `ocr`, model = the engine's name): [`Page::to_json`];
//! - the file's row in search: its text plus the recognised text (`parse::with_ocr`), so the photo is
//!   found by the words on it; reading the file again keeps it (`parse` adds the newest `ocr` result);
//! - videos: frames spread over the video ([`frames::sample`], through the ffmpeg of the setup step) are
//!   read like pictures; a result is `{"kind": "video", "every", "frames": [{"at", "width", "height",
//!   "text", "lines"}], "frames_read", "text"}`, keeping a frame only when its text differs from the frame
//!   before, and `text` holds each line once;
//! - «Чутливе»: the secrets check runs on the text with the recognised part, so a screenshot of a password
//!   or a code is marked like a text file would be. The user's own decision about a file is never changed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use lopdf::ObjectId;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_import::import;
use skrynia_media::frames::{self, Sampling};
use skrynia_media::tools::Tools;
use skrynia_parse::decode;
use skrynia_parse::entities;
use skrynia_parse::parse::{self, IMAGE_READABLE, OCR_PRIORITY};
use skrynia_parse::pillow::{self, Raster};
use skrynia_store::queue::{self, ResultMeta, Task};
use skrynia_store::{Pending, Priority, Result, Writer};

use crate::documents::{self, Turn};
use crate::pipeline::{self, Config, Engine, Page};

/// The queue kind and result step.
pub const KIND: &str = "ocr";
/// Bump when the reading changes, so that pictures are read again.
pub const VERSION: i64 = 1;

/// A picture as the user sees it: upright (EXIF orientation applied), transparent parts on white.
pub fn upright_rgb(data: &[u8]) -> std::result::Result<Raster, String> {
    let p = decode::open(data).map_err(|e| e.to_string())?;
    let mut rgb = p.rgb;
    if let Some(alpha) = &p.alpha {
        for (px, &a) in rgb.pixels.chunks_exact_mut(3).zip(alpha) {
            for c in px.iter_mut() {
                let v = u32::from(*c) * u32::from(a) + 255 * (255 - u32::from(a));
                *c = ((v + 127) / 255) as u8;
            }
        }
    }
    Ok(pillow::exif_transpose(&rgb, p.exif.orientation))
}

/// Write one picture's result: the result itself, its text in search and the secrets check.
pub fn save(con: &Connection, fid: &str, model: &str, page: &Value) -> Result<()> {
    let old = parse::ocr_text(con, fid)?;
    queue::save_result(
        con,
        fid,
        KIND,
        model,
        page,
        &ResultMeta {
            version: VERSION,
            ..Default::default()
        },
    )?;
    let new = page["text"].as_str().unwrap_or_default();
    let row: Option<(String, String, String)> = con
        .query_row(
            "SELECT name, path, body FROM search WHERE file_id=?",
            [fid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    // a file not read yet gets all this when it is read
    let Some((name, path, body)) = row else {
        return Ok(());
    };
    let base = match old.as_deref() {
        Some(o) if body == o => "",
        Some(o) => body
            .strip_suffix(o)
            .and_then(|b| b.strip_suffix("\n\n"))
            .unwrap_or(&body),
        None => &body,
    };
    let body = parse::with_ocr(base, new);
    parse::index_search(con, fid, &name, &path, &body)?;
    let extra: Option<String> =
        con.query_row("SELECT extra FROM files WHERE id=?", [fid], |r| r.get(0))?;
    let extra: Map<String, Value> = extra
        .and_then(|e| serde_json::from_str(&e).ok())
        .unwrap_or_default();
    let secrets = if body.is_empty() {
        entities::Secrets::default()
    } else {
        entities::scan_secrets(&body)
    };
    parse::apply_sensitive(con, fid, &secrets, parse::sensitive_user(&extra))
}

/// Queue every picture, document and video that has no reading yet (after the setup step installed the models, or for an
/// archive the Python app filled). Returns how many were queued.
pub fn queue_all(writer: &Writer) -> Result<usize> {
    writer
        .submit(Priority::Background, |con| {
            let kinds = IMAGE_READABLE
                .iter()
                .map(|k| format!("'{k}'"))
                .collect::<Vec<_>>()
                .join(",");
            let docs = documents::KINDS
                .iter()
                .map(|k| format!("'{k}'"))
                .collect::<Vec<_>>()
                .join(",");
            let ids: Vec<String> = {
                let mut st = con.prepare(&format!(
                    "SELECT id FROM files WHERE ((kind='image' AND sniffed IN ({kinds})) OR sniffed IN ({docs}) OR kind='video') AND NOT EXISTS
                     (SELECT 1 FROM results r WHERE r.file_id=files.id AND r.step=? AND r.version>=?)"
                ))?;
                let rows = st
                    .query_map(params![KIND, VERSION], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                rows
            };
            for id in &ids {
                queue::enqueue(con, KIND, id, None, OCR_PRIORITY)?;
            }
            Ok(ids.len())
        })
        .wait()
}

/// The user opened this picture: its text is read first.
pub fn hurry(writer: &Writer, fid: &str) -> Pending<()> {
    let fid = fid.to_string();
    writer.submit(Priority::User, move |con| {
        queue::enqueue(con, KIND, &fid, None, 0)
    })
}

/// What a run of the queue did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// Files with text found (pictures, or documents with text in their pictures).
    pub text: usize,
    /// Files read with no text in their pictures.
    pub empty: usize,
    /// Files that could not be opened (the task keeps the reason).
    pub failed: usize,
    /// The models themselves failed (not the picture): the run stopped and the picture went back to the
    /// queue. The reason, for the user.
    pub engine_error: Option<String>,
    /// Videos left in the queue because ffmpeg is not set up yet.
    pub waiting: usize,
}

/// What reading one file gave.
enum Outcome {
    Read {
        data: Value,
        text: bool,
    },
    Failed(String),
    Engine(String),
    Stopped,
    /// A video, and no ffmpeg to take its frames.
    Waiting,
}

/// How frames are taken from videos: the ffmpeg of the setup step and how often.
#[derive(Debug, Clone, Default)]
pub struct Videos {
    pub tools: Tools,
    pub sampling: Sampling,
}

/// The video's length in seconds, as reading the file found it.
pub fn video_duration(reader: &Connection, fid: &str) -> Result<Option<f64>> {
    let extra: Option<String> = reader
        .query_row("SELECT extra FROM files WHERE id=?", [fid], |r| r.get(0))
        .optional()?
        .flatten();
    Ok(extra
        .and_then(|e| serde_json::from_str::<Value>(&e).ok())
        .and_then(|v| v["duration"].as_f64()))
}

/// Text for comparing two frames: case and spacing do not count.
fn plain(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// A video: its frames, read like pictures.
fn read_video(
    path: &std::path::Path,
    duration: Option<f64>,
    engine: &mut dyn Engine,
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
    let (mut kept, mut lines, mut seen, mut last) = (
        Vec::new(),
        Vec::new(),
        std::collections::HashSet::new(),
        String::new(),
    );
    for frame in &taken {
        if stop.load(Ordering::Relaxed) {
            return Outcome::Stopped;
        }
        let Ok(rgb) = upright_rgb(&frame.bmp) else {
            continue;
        };
        let page = match pipeline::recognize(engine, &rgb, cfg) {
            Ok(p) => p,
            Err(e) => return Outcome::Engine(e),
        };
        if page.lines.is_empty() {
            last.clear();
            continue;
        }
        let text = page.text();
        let key = plain(&text);
        if key == last {
            continue;
        }
        for line in text.lines() {
            if seen.insert(plain(line)) {
                lines.push(line.to_string());
            }
        }
        last = key;
        kept.push(json!({
            "at": frame.at,
            "width": page.width,
            "height": page.height,
            "text": text,
            "lines": pipeline::lines_json(&page.lines, |p| p),
        }));
    }
    Outcome::Read {
        text: !lines.is_empty(),
        data: json!({
            "kind": "video",
            "every": videos.sampling.interval(duration),
            "frames": kept,
            "frames_read": taken.len(),
            "text": lines.join("\n"),
        }),
    }
}

fn read_image(bytes: &[u8], engine: &mut dyn Engine, cfg: &Config) -> Outcome {
    let rgb = match upright_rgb(bytes) {
        Ok(r) => r,
        Err(e) => return Outcome::Failed(format!("не вдалося відкрити зображення: {e}")),
    };
    match pipeline::recognize(engine, &rgb, cfg) {
        Ok(page) => Outcome::Read {
            text: !page.lines.is_empty(),
            data: page.to_json(),
        },
        Err(e) => Outcome::Engine(e),
    }
}

/// A PDF: every page's pictures, boxes on the page as the reader sees it ([`documents`]).
fn read_pdf(bytes: &[u8], engine: &mut dyn Engine, cfg: &Config, stop: &AtomicBool) -> Outcome {
    let pdf = match documents::Pdf::open(bytes) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return Outcome::Read {
                text: false,
                data: json!({"kind": "pdf", "encrypted": true, "pages": [], "text": ""}),
            }
        }
        Err(e) => return Outcome::Failed(format!("не вдалося відкрити PDF: {e}")),
    };
    let mut cache: HashMap<(ObjectId, Turn), Page> = HashMap::new();
    let (mut pages, mut texts, mut skipped) = (Vec::new(), Vec::new(), Map::new());
    let (mut read, mut covered) = (0usize, 0usize);
    for n in 1..=pdf.page_count() {
        if stop.load(Ordering::Relaxed) {
            return Outcome::Stopped;
        }
        let Some((info, scan)) = pdf.page(n) else {
            *skipped.entry("сторінка не читається").or_insert(json!(0)) = json!(
                skipped
                    .get("сторінка не читається")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    + 1
            );
            continue;
        };
        covered += scan.covered;
        for s in scan.skipped {
            let why = match s {
                documents::Skip::Unsupported(w) => w,
                documents::Skip::Broken(w) => format!("пошкоджене: {w}"),
            };
            let k = skipped.get(&why).and_then(Value::as_u64).unwrap_or(0);
            skipped.insert(why, json!(k + 1));
        }
        let mut lines = Vec::new();
        let mut page_text = Vec::new();
        for placed in scan.pictures {
            if read >= documents::MAX_PICTURES {
                break;
            }
            let key = placed.object.map(|o| (o, placed.turn));
            let page = match key.and_then(|k| cache.get(&k)) {
                Some(p) => p.clone(),
                None => {
                    read += 1;
                    match pipeline::recognize(engine, &placed.rgb, cfg) {
                        Ok(p) => {
                            if let Some(k) = key {
                                cache.insert(k, p.clone());
                            }
                            p
                        }
                        Err(e) => return Outcome::Engine(e),
                    }
                }
            };
            if page.lines.is_empty() {
                continue;
            }
            page_text.push(page.text());
            if let Value::Array(l) = pipeline::lines_json(&page.lines, |p| placed.map(p)) {
                lines.extend(l);
            }
        }
        if !lines.is_empty() {
            let r1 = |v: f64| (v * 10.0).round() / 10.0;
            pages.push(json!({
                "number": info.number,
                "width": r1(info.width),
                "height": r1(info.height),
                "rotate": info.rotate,
                "text_layer": info.has_text,
                "lines": lines,
            }));
            texts.push(page_text.join("\n"));
        }
    }
    Outcome::Read {
        text: !texts.is_empty(),
        data: json!({
            "kind": "pdf",
            "pages": pages,
            "text": texts.join("\n\n"),
            "pictures_read": read,
            "covered_by_text": covered,
            "skipped": skipped,
        }),
    }
}

/// An Office or OpenDocument file: the pictures kept in it, boxes in each picture's pixels.
fn read_office(
    bytes: Vec<u8>,
    engine: &mut dyn Engine,
    cfg: &Config,
    stop: &AtomicBool,
) -> Outcome {
    let pictures = match documents::office_pictures(bytes) {
        Ok(p) => p,
        Err(e) => return Outcome::Failed(format!("не вдалося відкрити документ: {e}")),
    };
    let (mut parts, mut texts, mut skipped) = (Vec::new(), Vec::new(), 0usize);
    for (path, data) in pictures {
        if stop.load(Ordering::Relaxed) {
            return Outcome::Stopped;
        }
        // drawings (EMF, WMF, SVG) and the like are not pictures with pixels
        let Ok(rgb) = upright_rgb(&data) else {
            skipped += 1;
            continue;
        };
        if rgb.width < documents::MIN_SIDE || rgb.height < documents::MIN_SIDE {
            continue;
        }
        let page = match pipeline::recognize(engine, &rgb, cfg) {
            Ok(p) => p,
            Err(e) => return Outcome::Engine(e),
        };
        if page.lines.is_empty() {
            continue;
        }
        texts.push(page.text());
        parts.push(json!({
            "path": path,
            "width": page.width,
            "height": page.height,
            "lines": pipeline::lines_json(&page.lines, |p| p),
        }));
    }
    Outcome::Read {
        text: !texts.is_empty(),
        data: json!({
            "kind": "document",
            "parts": parts,
            "text": texts.join("\n\n"),
            "skipped": skipped,
        }),
    }
}

fn read_one(
    reader: &Connection,
    fid: &str,
    engine: &mut dyn Engine,
    cfg: &Config,
    videos: &Videos,
    stop: &AtomicBool,
) -> Result<Outcome> {
    let row: Option<(String, Option<String>)> = reader
        .query_row("SELECT kind, sniffed FROM files WHERE id=?", [fid], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let (kind, sniffed) = row.unwrap_or_default();
    let path = match import::file_path(reader, fid)? {
        Some(p) => p,
        None => {
            return Ok(Outcome::Failed(
                "не вдалося відкрити файл: файла немає в архіві".into(),
            ))
        }
    };
    if kind == "video" {
        let duration = video_duration(reader, fid)?;
        return Ok(read_video(&path, duration, engine, cfg, videos, stop));
    }
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => return Ok(Outcome::Failed(format!("не вдалося відкрити файл: {e}"))),
    };
    Ok(match sniffed.as_deref() {
        Some("pdf") => read_pdf(&bytes, engine, cfg, stop),
        Some(k) if documents::KINDS.contains(&k) => read_office(bytes, engine, cfg, stop),
        _ => read_image(&bytes, engine, cfg),
    })
}

/// Read the files in the queue (pictures, scanned PDFs, documents with pictures), one at a time, until
/// the queue is empty, `limit` files are done or `stop` is set. A document stopped half way goes back to
/// the queue and is read from its start next time. Videos wait in the queue: see [`run_queue_with`].
pub fn run_queue(
    writer: &Writer,
    reader: &Connection,
    engine: &mut dyn Engine,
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

/// [`run_queue`], with the frames of videos read too, taken as `videos` says. Without ffmpeg, videos wait
/// in the queue and are counted in [`Counts::waiting`].
#[allow(clippy::too_many_arguments)]
pub fn run_queue_with(
    writer: &Writer,
    reader: &Connection,
    engine: &mut dyn Engine,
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
            Outcome::Read { data, text } => {
                if text {
                    counts.text += 1;
                } else {
                    counts.empty += 1;
                }
                let (fid, model) = (file_id.clone(), engine.name().to_string());
                writer
                    .submit(Priority::Background, move |con| {
                        save(con, &fid, &model, &data)?;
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
