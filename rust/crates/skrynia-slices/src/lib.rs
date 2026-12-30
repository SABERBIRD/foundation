//! Label notes, the label filter and saved slices («зрізи») of Скриня.
//!
//! - [`notes`]: every label may have its own Markdown note in the space's service folder
//!   (`.skrynia/labels/<name>.md`): the label's id, its aliases in the frontmatter and a free description
//!   below. The user decided this on 2026-12-12 («зразу в нотатці мітки зберігати аліаси»). The notes are
//!   read on every lookup, so an alias the user writes in another editor counts at once; the database is
//!   never changed by them.
//! - [`labels`]: which label a typed word means. A word matches a label's name, the user's own name for it,
//!   an alias (from its note, or from the database where the Python code keeps one), or the same word in the
//!   other alphabet (`Shrike` and `Шрайк`, by the shared name key). Two labels for one word are never
//!   guessed between: the caller is told both.
//! - [`filter`]: files by labels combined with «і» (all), «або» (any) and «без» (not), nested as deep as
//!   needed, together with the file's kind, its date, people, places and a distance from a point.
//! - [`slices`]: a filter saved under a name (`.skrynia/slices/<name>.md`), like a base in Obsidian. The
//!   file keeps a format version, and fields this version does not know are kept when it is saved again.
//! - [`both`]: saving a text of the window over a file another program changed meanwhile, so that both stay.
//!
//! Square brackets are written only into files (`[[Шрайк]]`, so a note links to the label's note); the
//! user types plain words. Nothing here changes a label or a membership: the rule of 2026-12-12 holds.

use std::path::{Path, PathBuf};

pub mod both;
pub mod filter;
pub mod find;
pub mod front;
pub mod labels;
pub mod notes;
pub mod slices;

/// An error for the user, in their language.
pub type Res<T> = Result<T, String>;

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The service folder of a space (for now, the archive's data folder is the one space).
pub fn service_dir(space: &Path) -> PathBuf {
    space.join(".skrynia")
}

/// Case-folded, NFC, trimmed: how two spellings of one word are compared exactly.
pub fn fold(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let t: String = text.trim().nfc().collect();
    caseless::default_case_fold_str(&t)
}

/// A label's text as written in a file, without the wiki-link brackets: `[[Шрайк|Shrike]]` → `Шрайк`
/// (the target, not the shown text), `[[Шрайк]]` → `Шрайк`, `Шрайк` → `Шрайк`.
pub fn unlink(text: &str) -> String {
    let t = text.trim();
    let inner = t
        .strip_prefix("[[")
        .and_then(|t| t.strip_suffix("]]"))
        .unwrap_or(t);
    inner.split('|').next().unwrap_or("").trim().to_string()
}

/// A label's name as a wiki-link, for a file.
pub fn link(name: &str) -> String {
    format!("[[{}]]", name.replace(['[', ']', '|'], ""))
}
