//! Saved slices («зрізи»): a filter kept under a name, like a base in Obsidian, one Markdown file each in
//! the space's service folder (`.skrynia/slices/<name>.md`).
//!
//! ```text
//! ---
//! skrynia: slice
//! format: 1
//! name: Шрайк без червоного
//! filter:
//!   all:
//!     - label: "[[Шрайк]]"
//!       id: 5b0e…
//!     - not:
//!         label: "[[Шрайк червоний]]"
//!         id: 9c41…
//! proposals: false
//! sort: newest
//! ---
//! What the slice is for (free text).
//! ```
//!
//! Labels are kept by id and by name: the id finds a renamed label, the name reads well and still works
//! if the id is gone. Saving over a slice keeps the fields this version does not know and the text below.
//! A note will later show a slice by one short link to this file (not built yet).

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::filter::Filter;
use crate::front::{self, Doc};
use crate::{fold, service_dir, Res};

pub const FOLDER: &str = "slices";
pub const FORMAT: i64 = 1;
pub const KIND: &str = "slice";

/// The slices' folder of a space.
pub fn dir(space: &Path) -> PathBuf {
    service_dir(space).join(FOLDER)
}

/// A saved slice as read from its file.
#[derive(Debug, Clone)]
pub struct Slice {
    /// Its file name without `.md`: how the window refers to it.
    pub file: String,
    pub name: String,
    pub format: i64,
    pub doc: Doc,
}

impl Slice {
    fn from_doc(path: &Path, doc: Doc) -> Slice {
        let file = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        Slice {
            name: doc
                .head
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| file.clone()),
            format: doc
                .head
                .get("format")
                .and_then(Value::as_i64)
                .unwrap_or(FORMAT),
            file,
            doc,
        }
    }

    /// The slice's filter (labels not yet looked up).
    pub fn filter(&self) -> Res<Filter> {
        if self.format > FORMAT {
            return Err(format!(
                "зріз «{}» записала новіша версія Скрині; онови програму, щоб його відкрити",
                self.name
            ));
        }
        Filter::from_json(&Value::Object(self.doc.head.clone()))
            .map_err(|e| format!("зріз «{}»: {e}", self.name))
    }

    pub fn description(&self) -> &str {
        self.doc.body.trim()
    }
}

/// The path of a slice's file, refusing anything but a plain file name in the slices' folder.
fn path_of(space: &Path, file: &str) -> Res<PathBuf> {
    if file.is_empty() || file.contains(['/', '\\', ':']) || file.starts_with('.') {
        return Err("такого зрізу немає".into());
    }
    Ok(dir(space).join(format!("{file}.md")))
}

/// All saved slices of a space, by name; a file that cannot be read is listed with its error.
pub fn list(space: &Path) -> Vec<Result<Slice, String>> {
    let mut out: Vec<Result<Slice, String>> = front::markdown_files(&dir(space))
        .into_iter()
        .filter_map(|p| match front::read(&p) {
            Ok(doc) => match doc.head.get("skrynia").and_then(Value::as_str) {
                None | Some(KIND) => Some(Ok(Slice::from_doc(&p, doc))),
                Some(_) => None,
            },
            Err(e) => Some(Err(e)),
        })
        .collect();
    out.sort_by_key(|s| match s {
        Ok(s) => (0, fold(&s.name)),
        Err(e) => (1, e.clone()),
    });
    out
}

/// One saved slice by its file name.
pub fn open(space: &Path, file: &str) -> Res<Slice> {
    let p = path_of(space, file)?;
    if !p.is_file() {
        return Err("такого зрізу немає".into());
    }
    Ok(Slice::from_doc(&p, front::read(&p)?))
}

/// Give a slice a new name: its file follows the name, everything else in it stays. A name another slice
/// already has is refused.
pub fn rename(space: &Path, file: &str, name: &str) -> Res<Slice> {
    let name = name.trim();
    if name.is_empty() {
        return Err("дай зрізу назву".into());
    }
    if name.chars().count() > 120 || name.contains(['\n', '\r']) {
        return Err("назва зрізу — один рядок до 120 знаків".into());
    }
    let s = open(space, file)?;
    if s.format > FORMAT {
        return Err(format!("зріз «{}» записала новіша версія Скрині", s.name));
    }
    if let Some(same) = list(space)
        .into_iter()
        .flatten()
        .find(|o| o.file != s.file && fold(&o.name) == fold(name))
    {
        return Err(format!("зріз «{}» уже є; дай іншу назву", same.name));
    }
    let old = path_of(space, file)?;
    let mut doc = s.doc;
    doc.head.insert("name".into(), json!(name));
    let path = if fold(&s.name) == fold(name) {
        old.clone()
    } else {
        front::free_path(&dir(space), name)
    };
    front::write(&path, &doc)?;
    if path != old {
        std::fs::remove_file(&old).map_err(|e| e.to_string())?;
    }
    Ok(Slice::from_doc(&path, doc))
}

/// Save a filter as a slice. `over`: the file of the slice being saved again (its unknown fields and text
/// stay); without it a new file is made, and a name another slice already has is refused, so nothing is
/// overwritten unasked. Returns the slice as written.
pub fn save(space: &Path, name: &str, filter: &Filter, over: Option<&str>) -> Res<Slice> {
    let name = name.trim();
    if name.is_empty() {
        return Err("дай зрізу назву".into());
    }
    if name.chars().count() > 120 || name.contains(['\n', '\r']) {
        return Err("назва зрізу — один рядок до 120 знаків".into());
    }
    let (path, mut doc) = match over {
        Some(file) => {
            let s = open(space, file)?;
            if s.format > FORMAT {
                return Err(format!("зріз «{}» записала новіша версія Скрині", s.name));
            }
            (path_of(space, file)?, s.doc)
        }
        None => {
            if let Some(same) = list(space)
                .into_iter()
                .flatten()
                .find(|s| fold(&s.name) == fold(name))
            {
                return Err(format!(
                    "зріз «{}» уже є; збережи поверх нього або дай іншу назву",
                    same.name
                ));
            }
            let mut doc = Doc::default();
            doc.head.insert("skrynia".into(), json!(KIND));
            doc.head.insert("format".into(), json!(FORMAT));
            (front::free_path(&dir(space), name), doc)
        }
    };
    doc.head.insert("name".into(), json!(name));
    if let Value::Object(fields) = filter.to_json(true) {
        for (k, v) in fields {
            doc.head.insert(k, v);
        }
    }
    front::write(&path, &doc)?;
    Ok(Slice::from_doc(&path, doc))
}

/// The folder a deleted slice is kept in, so «Скасувати» can bring it back (hidden: not listed as a slice).
fn deleted_dir(space: &Path) -> PathBuf {
    dir(space).join(".deleted")
}

/// Delete a slice: its file goes to the slices' hidden `.deleted` folder, nothing is lost. Returns the name
/// it is kept under there, for [`restore`].
pub fn delete(space: &Path, file: &str) -> Res<String> {
    let p = path_of(space, file)?;
    if !p.is_file() {
        return Err("такого зрізу немає".into());
    }
    let keep = deleted_dir(space);
    std::fs::create_dir_all(&keep).map_err(|e| e.to_string())?;
    let to = front::free_path(&keep, file);
    std::fs::rename(&p, &to).map_err(|e| e.to_string())?;
    Ok(to
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string())
}

/// Bring a deleted slice back (under a free name if another slice took its name meanwhile).
pub fn restore(space: &Path, kept: &str) -> Res<Slice> {
    if kept.is_empty() || kept.contains(['/', '\\', ':']) || kept.starts_with('.') {
        return Err("такого зрізу немає".into());
    }
    let from = deleted_dir(space).join(format!("{kept}.md"));
    if !from.is_file() {
        return Err("цього зрізу вже немає серед видалених".into());
    }
    let doc = front::read(&from)?;
    let name = doc
        .head
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or(kept)
        .to_string();
    if let Some(same) = list(space)
        .into_iter()
        .flatten()
        .find(|o| fold(&o.name) == fold(&name))
    {
        return Err(format!("зріз «{}» уже є", same.name));
    }
    let to = front::free_path(&dir(space), &name);
    std::fs::rename(&from, &to).map_err(|e| e.to_string())?;
    Ok(Slice::from_doc(&to, doc))
}

/// The text of a slice's file as it is now (to put it back after a save the user takes back).
pub fn text(space: &Path, file: &str) -> Res<String> {
    let p = path_of(space, file)?;
    std::fs::read_to_string(&p).map_err(|e| e.to_string())
}

/// Put back a slice's file as it was before a save (the text from [`text`]); it must still read as a slice. A save
/// changes only the head, so only the head goes back: what another program wrote below it since then stays.
pub fn put_back(space: &Path, file: &str, text: &str) -> Res<Slice> {
    let p = path_of(space, file)?;
    let mut doc = front::parse(text)?;
    if let Ok(now) = front::read(&p) {
        doc.body = now.body;
    }
    front::write(&p, &doc)?;
    Ok(Slice::from_doc(&p, doc))
}
