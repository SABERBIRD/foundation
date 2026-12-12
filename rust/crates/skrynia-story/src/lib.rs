//! A spoken story about an imported batch: «Розкажи, що це за подія».
//!
//! The user drops a pile of photos into the archive and says in a few words what happened. The story
//! becomes a note of its own (the recording stays as the original file, the note links to it and holds
//! the tidy text), and it guides the graphs: the days, people, places and labels it names weigh in when the
//! batch's photos are grouped into events and when they are matched to events the archive already knows.
//! His words of 2026-12-12: «щоб ця голосова нотатка стала … провідником чи компасом для наших
//! алгоритмів».
//!
//! - [`clean`]: the tidy text (punctuation, no «е», «ну» or repeats; nothing reworded);
//! - [`dates`]: the days a story names, as spans;
//! - [`cues`]: the days and the labels (by name, alias or stem) a story names;
//! - [`propose`]: the proposals — these photos look like one event, these fit an older event — each with
//!   its reasons; nothing is applied without the user's «так»;
//! - [`note`]: the story's note (Markdown, the recording linked as `![[…]]`) and its small service file.

pub mod clean;
pub mod cues;
pub mod dates;
pub mod note;
pub mod propose;

/// An error for the user, in their language.
pub type Res<T> = Result<T, String>;

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
