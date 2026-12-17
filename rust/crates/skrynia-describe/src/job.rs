//! The background job: queue kind `describe`, one photo at a time, with the model the user chose
//! ([`crate::current`]). It is the slowest step, so the work takes it last.
//!
//! What a description changes, in one write:
//!
//! - `results` (step `describe`, model = the catalog id): `{"title", "description", "text", "мова"?}`,
//!   where `text` is the description (what search reads) and `мова` marks an answer that was still not
//!   clean Ukrainian after a second try;
//! - the file's row in search: the description joins the recognised text (`parse::update_recognised`),
//!   so a photo is found by what is on it.
//!
//! The picture goes to the model alone, without the archive's context (folders, events, labels,
//! neighbours' descriptions): descriptions written with context made frames of one folder read alike
//! because of the prompt, not the picture (docs/decisions.md, 2026-12-08). Photos marked «Чутливе» and
//! photos in the bin are never described. The answer's language is checked in code and asked again once.

use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_import::import;
use skrynia_parse::parse::{self, IMAGE_READABLE};
use skrynia_parse::{decode, image, pillow};
use skrynia_store::queue::{self, ResultMeta, Task};
use skrynia_store::{Priority, Result, Writer};

use crate::server::Server;

/// The queue kind and result step (the Python archive used the same step).
pub const KIND: &str = "describe";
/// Bump when the prompt changes, so photos are described again. Version 1 keeps the descriptions the
/// Python archive wrote.
pub const VERSION: i64 = 1;
/// After every other step.
pub const PRIORITY: i64 = 80;
/// The picture's longer side for the model: the model's work grows with the area.
pub const SIDE: usize = 768;

pub const SYSTEM: &str =
    "Ти пишеш ВИКЛЮЧНО українською мовою, грамотно, без російських слів і без \
слів з інших мов (англійською лишай лише назви брендів і написи, як вони є на фото). Якщо не знаєш \
українського слова, опиши простіше, але українською.";

pub const PROMPT: &str = "Опиши фото для сімейного архіву (2–3 речення) і дай йому коротку назву \
(3–6 слів). Відповідай JSON: {\"title\": \"…\", \"description\": \"…\"}.\n\nПравила:\n\
- Пиши просто й конкретно: хто чи що на фото, що відбувається, предмети (особливо вироби, сумки), місце.\n\
- Не вигадуй імен, брендів, місць і подій, яких на фото не видно.\n\
- Не переписуй довгий текст з фото.";

/// What describes a picture: the running model, or a stand-in in tests.
pub trait Describer {
    /// The catalog id of the model.
    fn name(&self) -> &str;
    /// The model's answer to `prompt` about the JPEG; an error means the model itself failed.
    fn ask(
        &mut self,
        system: &str,
        prompt: &str,
        jpeg: &[u8],
    ) -> std::result::Result<String, String>;
}

impl Describer for Server {
    fn name(&self) -> &str {
        &self.model
    }
    fn ask(
        &mut self,
        system: &str,
        prompt: &str,
        jpeg: &[u8],
    ) -> std::result::Result<String, String> {
        Server::ask(self, system, prompt, jpeg)
    }
}

/// Why an answer is not clean Ukrainian: Russian letters, CJK, or too many Latin words.
pub fn language_problem(text: &str) -> Option<&'static str> {
    if text.chars().any(|c| "ыэъёЫЭЪЁ".contains(c)) {
        return Some("російські літери");
    }
    let cjk = |c: char| matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xac00..=0xd7af);
    if text.chars().any(cjk) {
        return Some("ієрогліфи");
    }
    let words: Vec<&str> = text
        .split(|c: char| !(c.is_alphabetic() || c == '\''))
        .filter(|w| w.chars().count() >= 3)
        .collect();
    let latin = words
        .iter()
        .filter(|w| w.chars().all(|c| c.is_ascii_alphabetic() || c == '\''))
        .count();
    if words.len() >= 6 && latin * 4 > words.len() {
        return Some("мішанина мов");
    }
    None
}

/// The title and the description from the model's answer: JSON (perhaps in a code fence), or else the
/// whole text as the description.
pub fn parse_answer(text: &str) -> (String, String) {
    let t = text.trim();
    let inner = t
        .strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(t)
        .trim();
    let json = inner
        .find('{')
        .zip(inner.rfind('}'))
        .and_then(|(a, b)| serde_json::from_str::<Value>(&inner[a..=b]).ok());
    match json {
        Some(v) if v["description"].is_string() => (
            v["title"].as_str().unwrap_or("").trim().to_string(),
            v["description"].as_str().unwrap_or("").trim().to_string(),
        ),
        _ => (String::new(), t.to_string()),
    }
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Ask about one picture, and once more when the answer is not Ukrainian.
pub fn describe(engine: &mut dyn Describer, jpeg: &[u8]) -> std::result::Result<Value, String> {
    let first = parse_answer(&engine.ask(SYSTEM, PROMPT, jpeg)?);
    let mut answer = first;
    let mut note = None;
    if let Some(bad) = language_problem(&format!("{} {}", answer.0, answer.1)) {
        let again = format!(
            "{PROMPT}\n\nУВАГА: попередня відповідь мала {bad}. Напиши ще раз ЛИШЕ українською."
        );
        answer = parse_answer(&engine.ask(SYSTEM, &again, jpeg)?);
        note = Some(
            language_problem(&format!("{} {}", answer.0, answer.1))
                .unwrap_or("виправлено з другої спроби"),
        );
    }
    let (title, description) = (cut(&answer.0, 120), cut(&answer.1, 1500));
    let mut out = json!({
        "title": title,
        "description": description,
        "text": description,
    });
    if let Some(n) = note {
        out["мова"] = json!(n);
    }
    Ok(out)
}

/// The picture as the model gets it: upright, at most [`SIDE`] pixels, JPEG.
pub fn picture(bytes: &[u8]) -> std::result::Result<Vec<u8>, String> {
    let p = decode::open(bytes).map_err(|e| e.to_string())?;
    let rgb = pillow::exif_transpose(&p.rgb, p.exif.orientation);
    let small = pillow::thumbnail(&rgb, (SIDE, SIDE));
    image::encode_jpeg(&small, 85).ok_or_else(|| "не вдалося стиснути зображення".into())
}

/// Save one description and put it in search.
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

/// Queue every photo with no description and no description task yet (not «Чутливе», not in the bin).
/// Cheap enough to run each round, so newly read photos join the queue. Returns how many were queued.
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
                    "SELECT id FROM files WHERE kind='image' AND sniffed IN ({kinds})
                     AND sensitive=0 AND trashed_at IS NULL
                     AND NOT EXISTS (SELECT 1 FROM results r WHERE r.file_id=files.id AND r.step=?1 AND r.version>=?2)
                     AND NOT EXISTS (SELECT 1 FROM tasks t WHERE t.file_id=files.id AND t.kind=?1)"
                ))?;
                let rows = st
                    .query_map(params![KIND, VERSION], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                rows
            };
            for id in &ids {
                queue::enqueue(con, KIND, id, None, PRIORITY)?;
            }
            Ok(ids.len())
        })
        .wait()
}

/// What a run of the queue did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub described: usize,
    /// Photos that could not be opened, or were marked «Чутливе» or put in the bin since queued.
    pub skipped: usize,
    pub failed: usize,
    /// The model itself failed: the run stopped and the photo went back to the queue.
    pub engine_error: Option<String>,
}

enum Outcome {
    Done(Value),
    Skip,
    Failed(String),
    Engine(String),
}

fn read_one(reader: &Connection, fid: &str, engine: &mut dyn Describer) -> Result<Outcome> {
    let row: Option<(i64, Option<String>)> = reader
        .query_row(
            "SELECT sensitive, trashed_at FROM files WHERE id=?",
            [fid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match row {
        Some((0, None)) => {}
        _ => return Ok(Outcome::Skip),
    }
    let Some(path) = import::file_path(reader, fid)? else {
        return Ok(Outcome::Failed("файла немає в архіві".into()));
    };
    let jpeg = match std::fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|b| picture(&b))
    {
        Ok(j) => j,
        Err(e) => return Ok(Outcome::Failed(format!("не вдалося відкрити фото: {e}"))),
    };
    Ok(match describe(engine, &jpeg) {
        Ok(v) => Outcome::Done(v),
        Err(e) => Outcome::Engine(e),
    })
}

/// Describe the queued photos one at a time, until the queue is empty, `limit` photos are done or
/// `stop` is set.
pub fn run_queue(
    writer: &Writer,
    reader: &Connection,
    engine: &mut dyn Describer,
    limit: Option<usize>,
    stop: &AtomicBool,
) -> Result<Counts> {
    let mut counts = Counts::default();
    let mut n = 0;
    writer
        .submit(Priority::Background, queue::requeue_stale)
        .wait()?;
    while !stop.load(Ordering::Relaxed) {
        let Some(Task { id, file_id }) = queue::queued(reader, KIND)?.into_iter().next() else {
            break;
        };
        if !writer
            .submit(Priority::Background, move |con| queue::start(con, id))
            .wait()?
        {
            continue;
        }
        match read_one(reader, &file_id, engine)? {
            Outcome::Done(data) => {
                counts.described += 1;
                let (fid, model) = (file_id.clone(), engine.name().to_string());
                writer
                    .submit(Priority::Background, move |con| {
                        save(con, &fid, &model, &data)?;
                        queue::finish(con, id)
                    })
                    .wait()?;
            }
            Outcome::Skip => {
                counts.skipped += 1;
                writer
                    .submit(Priority::Background, move |con| queue::finish(con, id))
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
        if limit.is_some_and(|l| n >= l) {
            break;
        }
    }
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        answers: Vec<String>,
        asked: Vec<String>,
    }

    impl Describer for Fake {
        fn name(&self) -> &str {
            "fake"
        }
        fn ask(
            &mut self,
            _s: &str,
            prompt: &str,
            _j: &[u8],
        ) -> std::result::Result<String, String> {
            self.asked.push(prompt.to_string());
            if self.answers.is_empty() {
                return Err("модель впала".into());
            }
            Ok(self.answers.remove(0))
        }
    }

    #[test]
    fn language_is_checked() {
        assert_eq!(
            language_problem("Чоловік тримає чорну сумку біля вікна."),
            None
        );
        assert_eq!(
            language_problem("Мужчина держит сумку, ещё"),
            Some("російські літери")
        );
        assert_eq!(language_problem("Сумка 包"), Some("ієрогліфи"));
        assert_eq!(
            language_problem("A man holds the black bag near window у кімнаті"),
            Some("мішанина мов")
        );
        // a brand among Ukrainian words is fine
        assert_eq!(
            language_problem("Чорний рюкзак byLEUS лежить на дерев'яному столі біля вікна"),
            None
        );
    }

    #[test]
    fn answers_are_read_as_json_or_text() {
        assert_eq!(
            parse_answer(
                "```json\n{\"title\": \"Рюкзак\", \"description\": \"Чорний рюкзак.\"}\n```"
            ),
            ("Рюкзак".into(), "Чорний рюкзак.".into())
        );
        assert_eq!(
            parse_answer("Просто текст."),
            (String::new(), "Просто текст.".into())
        );
    }

    #[test]
    fn a_russian_answer_is_asked_again() {
        let mut f = Fake {
            answers: vec![
                r#"{"title":"Сумка","description":"Чёрная сумка."}"#.into(),
                r#"{"title":"Сумка","description":"Чорна сумка."}"#.into(),
            ],
            asked: vec![],
        };
        let v = describe(&mut f, b"jpg").unwrap();
        assert_eq!(v["text"], "Чорна сумка.");
        assert_eq!(v["мова"], "виправлено з другої спроби");
        assert!(f.asked[1].contains("російські літери"));
        let mut broken = Fake {
            answers: vec![],
            asked: vec![],
        };
        assert!(describe(&mut broken, b"jpg").is_err());
    }
}
