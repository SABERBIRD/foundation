//! A story's note: `<data>/Розповіді/Розповідь 2026-12-12 15-30.md`, beside the recording
//! `Розповідь 2026-12-12 15-30.wav`.
//!
//! ```text
//! ---
//! skrynia: story
//! format: 1
//! batch: 42                  (the import the story is about)
//! recorded: 2026-12-12T15:30:00
//! audio: Розповідь 2026-12-12 15-30.wav
//! text: ready                (or `waiting`: the recording still waits for its text)
//! events:                    (events the user made or joined from this story, as links)
//!   - "[[Весілля Олі]]"
//! ---
//! ![[Розповідь 2026-12-12 15-30.wav]]
//!
//! Tidy text of the story…
//! ```
//!
//! The recording is the original and is never changed; the note links to it as Obsidian does (a player
//! when the note is read, a plain link line when it is edited). Only the tidy text is kept (his word of
//! 2026-12-12: the raw text is not kept; it can be heard again from the recording). The user may edit the
//! text: the note is his.
//!
//! The answers to proposals live in the service folder, `.skrynia/stories/<name>.json` (which proposals
//! he said «ні» to), so a «ні» is not asked again.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use skrynia_slices::front::{self, Doc};
use skrynia_slices::{link, service_dir};

use crate::{err, Res};

/// The stories' folder inside the data folder (a folder the user sees, like `Диктування`).
pub const FOLDER: &str = "Розповіді";
/// What `skrynia:` says in a story note.
pub const KIND: &str = "story";
pub const FORMAT: i64 = 1;

pub fn dir(data: &Path) -> PathBuf {
    data.join(FOLDER)
}

fn service(data: &Path) -> PathBuf {
    service_dir(data).join("stories")
}

/// A story.
#[derive(Debug, Clone, PartialEq)]
pub struct Story {
    /// The note's file name without `.md` (the story's name).
    pub name: String,
    pub path: PathBuf,
    pub batch: Option<i64>,
    pub recorded: String,
    /// The recording's file name, beside the note.
    pub audio: Option<String>,
    /// The recording still waits for its text.
    pub waiting: bool,
    pub events: Vec<String>,
    /// The note's text as written (with the recording's link line).
    pub body: String,
}

impl Story {
    /// The story's words: the text without the recording's link lines.
    pub fn text(&self) -> String {
        self.body
            .lines()
            .filter(|l| !(l.trim_start().starts_with("![[") && l.trim_end().ends_with("]]")))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    }

    pub fn audio_path(&self) -> Option<PathBuf> {
        let dir = self.path.parent()?;
        self.audio.as_ref().map(|a| dir.join(a))
    }

    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name, "path": self.path.display().to_string(), "batch": self.batch,
            "recorded": self.recorded, "audio": self.audio_path().map(|p| p.display().to_string()),
            "audio_name": self.audio, "waiting": self.waiting, "events": self.events,
            "body": self.body, "text": self.text(),
        })
    }

    fn from_doc(path: &Path, doc: &Doc) -> Option<Story> {
        if doc.head.get("skrynia").and_then(Value::as_str) != Some(KIND) {
            return None;
        }
        let s = |k: &str| doc.head.get(k).and_then(Value::as_str).map(str::to_string);
        Some(Story {
            name: path.file_stem()?.to_str()?.to_string(),
            path: path.to_path_buf(),
            batch: doc.head.get("batch").and_then(Value::as_i64),
            recorded: s("recorded").unwrap_or_default(),
            audio: s("audio").map(|a| skrynia_slices::unlink(&a)),
            waiting: s("text").as_deref() == Some("waiting"),
            events: doc
                .head
                .get("events")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(skrynia_slices::unlink)
                        .collect()
                })
                .unwrap_or_default(),
            body: doc.body.clone(),
        })
    }
}

/// Read one story note.
pub fn read(path: &Path) -> Res<Story> {
    let doc = front::read(path)?;
    Story::from_doc(path, &doc).ok_or_else(|| format!("{} — не нотатка розповіді", path.display()))
}

/// Every story, the newest first.
pub fn list(data: &Path) -> Vec<Story> {
    let mut out: Vec<Story> = front::markdown_files(&dir(data))
        .iter()
        .filter_map(|p| read(p).ok())
        .collect();
    out.sort_by(|a, b| b.recorded.cmp(&a.recorded).then(b.name.cmp(&a.name)));
    out
}

fn stamp() -> (String, String) {
    let now = chrono::Local::now();
    (
        now.format("%Y-%m-%d %H-%M").to_string(),
        now.format("%Y-%m-%dT%H:%M:%S").to_string(),
    )
}

fn body_with(audio: Option<&str>, text: &str) -> String {
    let mut b = String::new();
    if let Some(a) = audio {
        b.push_str(&format!("![[{a}]]\n\n"));
    }
    b.push_str(text.trim());
    if !text.trim().is_empty() {
        b.push('\n');
    }
    b
}

/// A new story for a batch: the recording (16-bit WAV, written once and never changed) and the note.
/// With a recording and no text yet, the note says it waits for its text (the background work does it
/// first of all).
pub fn create(
    data: &Path,
    batch: Option<i64>,
    wav: Option<&[u8]>,
    text: Option<&str>,
) -> Res<Story> {
    let folder = dir(data);
    std::fs::create_dir_all(&folder).map_err(err)?;
    let (name_stamp, recorded) = stamp();
    let path = front::free_path(&folder, &format!("Розповідь {name_stamp}"));
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Розповідь")
        .to_string();
    let audio = match wav {
        Some(bytes) => {
            let a = format!("{name}.wav");
            let p = folder.join(&a);
            if p.exists() {
                return Err(format!("{} вже є", p.display()));
            }
            std::fs::write(&p, bytes).map_err(err)?;
            Some(a)
        }
        None => None,
    };
    let mut head = Map::new();
    head.insert("skrynia".into(), json!(KIND));
    head.insert("format".into(), json!(FORMAT));
    if let Some(b) = batch {
        head.insert("batch".into(), json!(b));
    }
    head.insert("recorded".into(), json!(recorded));
    if let Some(a) = &audio {
        head.insert("audio".into(), json!(a));
    }
    let waiting = audio.is_some() && text.is_none_or(|t| t.trim().is_empty());
    head.insert(
        "text".into(),
        json!(if waiting { "waiting" } else { "ready" }),
    );
    let doc = Doc {
        head,
        body: body_with(audio.as_deref(), text.unwrap_or("")),
    };
    front::write(&path, &doc)?;
    read(&path)
}

/// Put the story's text in (the tidy text when it comes from the recording, or what the user wrote). The
/// recording's link line stays on top; the rest of the note's head is kept.
pub fn set_text(story: &Story, text: &str) -> Res<Story> {
    let mut doc = front::read(&story.path)?;
    doc.head.insert("text".into(), json!("ready"));
    doc.body = body_with(story.audio.as_deref(), text);
    front::write(&story.path, &doc)?;
    read(&story.path)
}

/// Save the note's body as the user edited it (the link line is his to keep or move).
pub fn set_body(story: &Story, body: &str) -> Res<Story> {
    let mut doc = front::read(&story.path)?;
    if !body.trim().is_empty() {
        doc.head.insert("text".into(), json!("ready"));
    }
    doc.body = if body.ends_with('\n') {
        body.to_string()
    } else {
        format!("{body}\n")
    };
    front::write(&story.path, &doc)?;
    read(&story.path)
}

/// Tie the story to a batch (a story told before or after the import).
pub fn set_batch(story: &Story, batch: i64) -> Res<Story> {
    let mut doc = front::read(&story.path)?;
    doc.head.insert("batch".into(), json!(batch));
    front::write(&story.path, &doc)?;
    read(&story.path)
}

/// Note an event the user made or joined from this story (as a link to its label's note).
pub fn add_event(story: &Story, name: &str) -> Res<Story> {
    let mut doc = front::read(&story.path)?;
    let mut events: Vec<Value> = doc
        .head
        .get("events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let l = link(name);
    if !events.iter().any(|e| e.as_str() == Some(l.as_str())) {
        events.push(json!(l));
    }
    doc.head.insert("events".into(), Value::Array(events));
    front::write(&story.path, &doc)?;
    read(&story.path)
}

fn answers_path(data: &Path, story: &Story) -> PathBuf {
    service(data).join(format!("{}.json", story.name))
}

/// The proposals the user said «ні» to.
pub fn declined(data: &Path, story: &Story) -> BTreeSet<String> {
    std::fs::read_to_string(answers_path(data, story))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v["declined"].as_array().cloned())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Remember a «ні».
pub fn decline(data: &Path, story: &Story, key: &str) -> Res<()> {
    let mut d = declined(data, story);
    d.insert(key.to_string());
    let p = answers_path(data, story);
    std::fs::create_dir_all(p.parent().unwrap()).map_err(err)?;
    let tmp = p.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_string_pretty(&json!({"declined": d})).unwrap(),
    )
    .map_err(err)?;
    std::fs::rename(&tmp, &p).map_err(err)
}

/// Stories whose recording waits for its text, oldest first (the background work takes them first).
pub fn waiting(data: &Path) -> Vec<Story> {
    let mut v: Vec<Story> = list(data)
        .into_iter()
        .filter(|s| s.waiting && s.audio_path().is_some_and(|p| p.is_file()))
        .collect();
    v.reverse();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_story_with_its_recording() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path();
        let s = create(data, Some(7), Some(b"RIFF....WAVE"), None).unwrap();
        assert!(s.waiting);
        assert_eq!(s.batch, Some(7));
        let audio = s.audio_path().unwrap();
        assert!(audio.is_file());
        assert!(s
            .body
            .starts_with(&format!("![[{}]]", s.audio.as_ref().unwrap())));
        assert_eq!(s.text(), "");
        assert_eq!(waiting(data).len(), 1);
        // the text comes: the link stays on top, the note is ready
        let s = set_text(&s, "Ми були в Карпатах.").unwrap();
        assert!(!s.waiting);
        assert_eq!(s.text(), "Ми були в Карпатах.");
        assert!(waiting(data).is_empty());
        // the recording is untouched
        assert_eq!(std::fs::read(&audio).unwrap(), b"RIFF....WAVE");
        // the user edits the note; an event is added; a «ні» is remembered
        let s = set_body(&s, "![[x.wav]]\n\nМи були в Карпатах з Андрієм.").unwrap();
        assert_eq!(s.text(), "Ми були в Карпатах з Андрієм.");
        let s = add_event(&s, "Карпати 2026").unwrap();
        let s = add_event(&s, "Карпати 2026").unwrap();
        assert_eq!(s.events, vec!["Карпати 2026"]);
        decline(data, &s, "together:abc").unwrap();
        assert!(declined(data, &s).contains("together:abc"));
        assert_eq!(list(data).len(), 1);
        let raw = std::fs::read_to_string(&s.path).unwrap();
        assert!(raw.contains("skrynia: story"));
        assert!(raw.contains("[[Карпати 2026]]"));
    }

    #[test]
    fn a_typed_story_and_two_in_one_minute() {
        let tmp = tempfile::tempdir().unwrap();
        let a = create(tmp.path(), None, None, Some("Весілля Олі")).unwrap();
        let b = create(tmp.path(), Some(3), None, Some("Друга")).unwrap();
        assert_ne!(a.path, b.path);
        assert!(!a.waiting && a.audio.is_none());
        assert_eq!(a.text(), "Весілля Олі");
        let b = set_batch(&b, 4).unwrap();
        assert_eq!(b.batch, Some(4));
    }
}
