//! A note for each label: `.skrynia/labels/<name>.md` in the space's service folder.
//!
//! ```text
//! ---
//! skrynia: label
//! format: 1
//! id: 5b0e…            (the label's UUID in the archive)
//! name: Шрайк           (its name when the note was written; a record, not a rename)
//! aliases:
//!   - Shrike
//!   - Сорокопуд
//! ---
//! Free description, as long as the user likes.
//! ```
//!
//! The user's decision of 2026-12-12: aliases live in the label's note. A note written by hand without
//! an id belongs to the label of its name (or its file name), when exactly one label has it. Fields this
//! version does not know are kept when a note is written again, and so is the text below the frontmatter.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::front::{self, Doc};
use crate::{fold, service_dir, unlink, Res};

/// The notes' folder inside the service folder.
pub const FOLDER: &str = "labels";
/// The note format this version writes.
pub const FORMAT: i64 = 1;
/// What `skrynia:` says in a label note.
pub const KIND: &str = "label";

/// The label notes' folder of a space.
pub fn dir(space: &Path) -> PathBuf {
    service_dir(space).join(FOLDER)
}

/// A label's note.
#[derive(Debug, Clone)]
pub struct Note {
    pub path: PathBuf,
    /// The label's UUID; a hand-written note may have none.
    pub id: Option<String>,
    /// The name written in the note (or, without one, the file name).
    pub name: String,
    pub aliases: Vec<String>,
    /// The format the note says it has.
    pub format: i64,
    pub doc: Doc,
}

impl Note {
    fn from_doc(path: &Path, doc: Doc) -> Note {
        let text = |v: &Value| v.as_str().map(unlink).filter(|s| !s.is_empty());
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let aliases = match doc.head.get("aliases").or_else(|| doc.head.get("alias")) {
            Some(Value::Array(a)) => a.iter().filter_map(text).collect(),
            Some(v) => text(v).into_iter().collect(),
            None => Vec::new(),
        };
        Note {
            path: path.to_path_buf(),
            id: doc
                .head
                .get("id")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty()),
            name: doc.head.get("name").and_then(text).unwrap_or(stem),
            aliases: dedupe(aliases),
            format: doc
                .head
                .get("format")
                .and_then(Value::as_i64)
                .unwrap_or(FORMAT),
            doc,
        }
    }

    /// The text below the frontmatter: the label's description.
    pub fn description(&self) -> &str {
        self.doc.body.trim()
    }

    /// Every word this note gives for its label: its name, its file name and its aliases.
    pub fn words(&self) -> Vec<String> {
        let stem = self
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string);
        let mut all = vec![self.name.clone()];
        all.extend(stem);
        all.extend(self.aliases.iter().cloned());
        dedupe(all)
    }
}

fn dedupe(words: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    words
        .into_iter()
        .map(|w| w.trim().to_string())
        .filter(|w| !w.is_empty() && seen.insert(fold(w)))
        .collect()
}

/// All label notes of a space, and what could not be read.
#[derive(Debug, Default)]
pub struct Loaded {
    pub notes: Vec<Note>,
    pub warnings: Vec<String>,
}

impl Loaded {
    /// The note of a label.
    pub fn of(&self, id: &str) -> Option<&Note> {
        self.notes.iter().find(|n| n.id.as_deref() == Some(id))
    }
}

/// Read every label note of a space. A note that cannot be read, or that repeats another note's id, is
/// left out with a warning; nothing is changed on disk.
pub fn load(space: &Path) -> Loaded {
    let mut out = Loaded::default();
    let mut ids = HashSet::new();
    for path in front::markdown_files(&dir(space)) {
        let doc = match front::read(&path) {
            Ok(d) => d,
            Err(e) => {
                out.warnings.push(e);
                continue;
            }
        };
        match doc.head.get("skrynia").and_then(Value::as_str) {
            None | Some(KIND) => {}
            Some(_) => continue,
        }
        let note = Note::from_doc(&path, doc);
        if let Some(id) = &note.id {
            if !ids.insert(id.clone()) {
                out.warnings.push(format!(
                    "{}: ця мітка вже має іншу нотатку, цю пропущено",
                    path.display()
                ));
                continue;
            }
        }
        out.notes.push(note);
    }
    out
}

/// Write a label's aliases into its note, making the note if it has none (named after the label). The
/// rest of the note stays as it was. Returns the note's path.
pub fn write_aliases(
    space: &Path,
    existing: Option<&Note>,
    id: &str,
    name: &str,
    aliases: &[String],
) -> Res<PathBuf> {
    let (path, mut doc) = match existing {
        Some(n) => {
            if n.format > FORMAT {
                return Err(format!(
                    "нотатку «{}» записала новіша версія Скрині; онови програму, щоб її змінювати",
                    n.name
                ));
            }
            (n.path.clone(), n.doc.clone())
        }
        None => {
            let mut doc = Doc::default();
            doc.head.insert("skrynia".into(), json!(KIND));
            doc.head.insert("format".into(), json!(FORMAT));
            doc.head.insert("id".into(), json!(id));
            doc.head.insert("name".into(), json!(name));
            (front::free_path(&dir(space), name), doc)
        }
    };
    doc.head.entry("id").or_insert_with(|| json!(id));
    doc.head.remove("alias");
    doc.head.insert(
        "aliases".into(),
        Value::Array(
            dedupe(aliases.to_vec())
                .into_iter()
                .map(Value::String)
                .collect(),
        ),
    );
    front::write(&path, &doc)?;
    Ok(path)
}
