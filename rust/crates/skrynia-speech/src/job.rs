//! The background job: queue kind `speech`, one recording or video at a time, each result written through
//! the single writer so the interface never waits on it.
//!
//! - The sound comes through the ffmpeg of the setup step ([`audio::samples`]); without it, recordings
//!   wait in the queue. A video with no sound gets an empty result and is not read again.
//! - `results` (step `speech`, model = the engine's name): [`crate::decode::Transcript::to_json`] — the language, the
//!   phrases with their times (start, end, text, how sure, who said it), the paragraphs, the voices and
//!   the whole text.
//! - With a speaker model ([`crate::speakers`]), the voices are told apart: each phrase gets its speaker
//!   («Мовець 1», «Мовець 2»), a paragraph starts where the voice changes, and `voices_model` names the
//!   model. If the speaker model fails, the text is kept without speakers and `voices_error` says why.
//! - The text goes into search with the rest of the file's recognised text
//!   ([`parse::update_recognised`]), and the secrets check runs on it, so a voice message with a card
//!   number is marked «Чутливе» like a text would be. The user's own decision is never changed.

use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_import::import;
use skrynia_media::audio;
use skrynia_media::frames;
use skrynia_media::tools::Tools;
use skrynia_parse::parse::{self, speech_priority, SPEECH_EXT};
use skrynia_store::queue::{self, ResultMeta, Task};
use skrynia_store::{Pending, Priority, Result, Writer};

use crate::decode::{self, transcribe, Options};
use crate::engine::SpeechEngine;
use crate::speakers::{self, VoiceEngine};
use crate::tokens::Tokenizer;

/// The queue kind and result step.
pub const KIND: &str = "speech";
/// Bump when the reading changes, so that recordings are read again.
pub const VERSION: i64 = 1;

/// How sound is taken and read.
#[derive(Debug, Clone)]
pub struct Sound {
    /// The ffmpeg of the setup step.
    pub tools: Tools,
    /// Longer recordings are read up to here (seconds).
    pub max_seconds: Option<f64>,
    pub options: Options,
    /// How voices are told apart (when there is a speaker model).
    pub voices: speakers::Options,
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            tools: Tools::default(),
            max_seconds: Some(3.0 * 3600.0),
            options: Options::default(),
            voices: speakers::Options::default(),
        }
    }
}

/// Write one recording's result, its text in search and the secrets check.
pub fn save(con: &Connection, fid: &str, model: &str, data: &Value) -> Result<()> {
    let old = parse::recognised_text(con, fid)?;
    queue::save_result(
        con,
        fid,
        KIND,
        model,
        data,
        &ResultMeta {
            version: VERSION,
            ..Default::default()
        },
    )?;
    parse::update_recognised(con, fid, old.as_deref())
}

/// The SQL condition of files that are read for speech.
fn readable() -> String {
    let ext = SPEECH_EXT
        .iter()
        .map(|e| format!("'{e}'"))
        .collect::<Vec<_>>()
        .join(",");
    format!("(kind IN ('audio','video') OR ext IN ({ext}))")
}

/// Queue every recording and video that has no reading yet (after the setup step installed the model).
/// Returns how many were queued.
pub fn queue_all(writer: &Writer) -> Result<usize> {
    writer
        .submit(Priority::Background, |con| {
            let ids: Vec<(String, String)> = {
                let mut st = con.prepare(&format!(
                    "SELECT id, kind FROM files WHERE {} AND trashed_at IS NULL AND NOT EXISTS
                     (SELECT 1 FROM results r WHERE r.file_id=files.id AND r.step=? AND r.version>=?)",
                    readable()
                ))?;
                let rows = st
                    .query_map(params![KIND, VERSION], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                rows
            };
            for (id, kind) in &ids {
                queue::enqueue(con, KIND, id, None, speech_priority(kind))?;
            }
            Ok(ids.len())
        })
        .wait()
}

/// The user opened this recording: it is read first.
pub fn hurry(writer: &Writer, fid: &str) -> Pending<()> {
    let fid = fid.to_string();
    writer.submit(Priority::User, move |con| {
        queue::enqueue(con, KIND, &fid, None, 0)
    })
}

/// The newest reading of a file, if there is one.
pub fn result(reader: &Connection, fid: &str) -> Result<Option<Value>> {
    let data: Option<String> = reader
        .query_row(
            "SELECT data FROM results WHERE file_id=? AND step=? AND status='ok'
             ORDER BY created_at DESC LIMIT 1",
            params![fid, KIND],
            |r| r.get(0),
        )
        .optional()?;
    Ok(data.and_then(|d| serde_json::from_str(&d).ok()))
}

/// What a run of the queue did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// Recordings with speech found.
    pub spoken: usize,
    /// Recordings with no speech (or no sound at all).
    pub silent: usize,
    /// Files that could not be opened (the task keeps the reason).
    pub failed: usize,
    /// The model itself failed (not the recording): the run stopped and the recording went back to the
    /// queue. The reason, for the user.
    pub engine_error: Option<String>,
    /// Recordings left in the queue because ffmpeg is not set up yet.
    pub waiting: usize,
}

enum Outcome {
    Read { data: Value, spoken: bool },
    Failed(String),
    Engine(String),
    Stopped,
    Waiting,
}

#[allow(clippy::too_many_arguments)]
fn read_one(
    reader: &Connection,
    fid: &str,
    engine: &mut dyn SpeechEngine,
    tk: &Tokenizer,
    voices: Option<&mut dyn VoiceEngine>,
    sound: &Sound,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(f64),
) -> Result<Outcome> {
    let Some(path) = import::file_path(reader, fid)? else {
        return Ok(Outcome::Failed(
            "не вдалося відкрити файл: файла немає в архіві".into(),
        ));
    };
    let samples = match audio::samples(&sound.tools, &path, sound.max_seconds, stop) {
        Ok(Some(s)) => s,
        Ok(None) => {
            return Ok(Outcome::Read {
                data: json!({"sound": false, "language": null, "segments": [], "paragraphs": [], "text": ""}),
                spoken: false,
            })
        }
        Err(frames::Error::NoTools) => return Ok(Outcome::Waiting),
        Err(frames::Error::Stopped) => return Ok(Outcome::Stopped),
        Err(frames::Error::Failed(e)) => {
            return Ok(Outcome::Failed(format!("не вдалося взяти звук: {e}")))
        }
    };
    let cut = sound
        .max_seconds
        .filter(|m| samples.len() as f64 >= m * audio::RATE as f64 - 1.0);
    Ok(
        match transcribe(engine, tk, &samples, &sound.options, stop, progress) {
            Ok(mut t) => {
                let spoken = !t.segments.is_empty();
                let mut told: Option<std::result::Result<String, String>> = None;
                if let (true, Some(v)) = (spoken, voices) {
                    told = Some(
                        speakers::assign(&mut t, &samples, v, &sound.voices, &sound.options)
                            .map(|()| v.name().to_string()),
                    );
                }
                let mut data = t.to_json();
                match told {
                    Some(Ok(name)) => data["voices_model"] = json!(name),
                    Some(Err(e)) => data["voices_error"] = json!(e),
                    None => {}
                }
                data["sound"] = json!(true);
                if let Some(m) = cut {
                    data["cut_at"] = json!(m);
                }
                Outcome::Read { data, spoken }
            }
            Err(decode::Error::Stopped) => Outcome::Stopped,
            Err(decode::Error::Engine(e)) => Outcome::Engine(e),
        },
    )
}

/// Read the recordings in the queue, one at a time, until the queue is empty, `limit` are done or `stop`
/// is set; with a speaker model, voices are told apart too. `progress` hears of each file as it is done; `seconds` of each reading as it goes (seconds of
/// the recording read so far). A recording stopped half way goes back to the queue.
#[allow(clippy::too_many_arguments)]
pub fn run_queue(
    writer: &Writer,
    reader: &Connection,
    engine: &mut dyn SpeechEngine,
    tk: &Tokenizer,
    mut voices: Option<&mut dyn VoiceEngine>,
    sound: &Sound,
    limit: Option<usize>,
    stop: &AtomicBool,
    mut progress: impl FnMut(usize, &str),
    mut seconds: impl FnMut(&str, f64),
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
        let mut each = |s: f64| seconds(&file_id, s);
        match read_one(
            reader,
            &file_id,
            engine,
            tk,
            voices.as_mut().map(|v| &mut **v as &mut dyn VoiceEngine),
            sound,
            stop,
            &mut each,
        )? {
            Outcome::Read { data, spoken } => {
                if spoken {
                    counts.spoken += 1;
                } else {
                    counts.silent += 1;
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

/// A reading as text with times, one phrase a line (`[0:05] Привіт.`), an empty line between paragraphs;
/// with two voices or more, the speaker where the voice changes (`[0:05] Мовець 1: Привіт.`).
pub fn timed_text(data: &Value) -> String {
    let segs = data["segments"].as_array().cloned().unwrap_or_default();
    let labels: Vec<String> = data["speakers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| s["label"].as_str().unwrap_or_default().to_string())
        .collect();
    let mut last: Option<u64> = None;
    let mut out = Vec::new();
    for p in data["paragraphs"].as_array().into_iter().flatten() {
        let lines: Vec<String> = p
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| segs.get(i.as_u64()? as usize))
            .map(|s| {
                let t = s["start"].as_f64().unwrap_or(0.0) as u64;
                let when = if t >= 3600 {
                    format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
                } else {
                    format!("{}:{:02}", t / 60, t % 60)
                };
                let who = s["speaker"].as_u64();
                let label = match who {
                    Some(k) if labels.len() >= 2 && who != last => labels
                        .get(k as usize)
                        .map(|l| format!("{l}: "))
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                last = who;
                format!("[{when}] {label}{}", s["text"].as_str().unwrap_or_default())
            })
            .collect();
        out.push(lines.join("\n"));
    }
    out.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timed_text_names_the_voice_where_it_changes() {
        let data = json!({
            "segments": [
                {"start": 0.0, "text": "Привіт.", "speaker": 0},
                {"start": 2.0, "text": "Як справи?", "speaker": 0},
                {"start": 4.0, "text": "Добре.", "speaker": 1},
                {"start": 3700.0, "text": "А ти?", "speaker": 0},
            ],
            "paragraphs": [[0, 1], [2], [3]],
            "speakers": [{"label": "Мовець 1"}, {"label": "Мовець 2"}],
        });
        assert_eq!(
            timed_text(&data),
            "[0:00] Мовець 1: Привіт.\n[0:02] Як справи?\n\n[0:04] Мовець 2: Добре.\n\n[1:01:40] Мовець 1: А ти?"
        );
    }
}
