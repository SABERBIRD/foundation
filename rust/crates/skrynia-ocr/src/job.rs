//! The background job: queue kind `ocr`, one picture at a time, each result written through the single
//! writer so the interface never waits on it.
//!
//! What a result changes, in one write:
//!
//! - `results` (step `ocr`, model = the engine's name): [`Page::to_json`];
//! - the file's row in search: its text plus the recognised text (`parse::with_ocr`), so the photo is
//!   found by the words on it; reading the file again keeps it (`parse` adds the newest `ocr` result);
//! - «Чутливе»: the secrets check runs on the text with the recognised part, so a screenshot of a password
//!   or a code is marked like a text file would be. The user's own decision about a file is never changed.

use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{Map, Value};
use skrynia_import::import;
use skrynia_parse::decode;
use skrynia_parse::entities;
use skrynia_parse::parse::{self, IMAGE_READABLE, OCR_PRIORITY};
use skrynia_parse::pillow::{self, Raster};
use skrynia_store::queue::{self, ResultMeta, Task};
use skrynia_store::{Pending, Priority, Result, Writer};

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

/// Queue every picture that has no reading yet (after the setup step installed the models, or for an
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
                    "SELECT id FROM files WHERE kind='image' AND sniffed IN ({kinds}) AND NOT EXISTS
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
    /// Pictures with text found.
    pub text: usize,
    /// Pictures read with no text on them.
    pub empty: usize,
    /// Pictures that could not be opened (the task keeps the reason).
    pub failed: usize,
    /// The models themselves failed (not the picture): the run stopped and the picture went back to the
    /// queue. The reason, for the user.
    pub engine_error: Option<String>,
}

/// Read the pictures in the queue, one at a time, until the queue is empty, `limit` pictures are done or
/// `stop` is set.
pub fn run_queue(
    writer: &Writer,
    reader: &Connection,
    engine: &mut dyn Engine,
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
        let picture = import::file_path(reader, &file_id)?
            .ok_or_else(|| "файла немає в архіві".to_string())
            .and_then(|p| std::fs::read(p).map_err(|e| e.to_string()))
            .and_then(|data| upright_rgb(&data));
        let rgb = match picture {
            Ok(rgb) => rgb,
            Err(e) => {
                counts.failed += 1;
                let msg = format!("не вдалося відкрити зображення: {e}");
                writer
                    .submit(Priority::Background, move |con| queue::fail(con, id, &msg))
                    .wait()?;
                n += 1;
                progress(n, &file_id);
                continue;
            }
        };
        let page: Page = match pipeline::recognize(engine, &rgb, cfg) {
            Ok(p) => p,
            Err(e) => {
                writer
                    .submit(Priority::Background, move |con| queue::release(con, id))
                    .wait()?;
                counts.engine_error = Some(e);
                break;
            }
        };
        if page.lines.is_empty() {
            counts.empty += 1;
        } else {
            counts.text += 1;
        }
        let (fid, model, data) = (file_id.clone(), engine.name().to_string(), page.to_json());
        writer
            .submit(Priority::Background, move |con| {
                save(con, &fid, &model, &data)?;
                queue::finish(con, id)
            })
            .wait()?;
        n += 1;
        progress(n, &file_id);
        if limit.is_some_and(|l| n >= l) {
            break;
        }
    }
    Ok(counts)
}
