//! Import into the Скриня archive and the duplicate groups for review: the Rust side of `importer.py`,
//! `sniff.py`, the date readers it uses and `dups.py`.
//!
//! - [`import`]: copy and hash in one pass, file new originals by date, record every origin, find project
//!   folders, queue the content reading.
//! - [`dups`]: group the same picture saved again, made smaller, turned, cropped or shot as a burst. It only
//!   proposes; nothing goes to the trash and no label moves on its own (the user's rule of 2026-12-12).
//! - [`emptying`]: the trash empties itself after the days, or over the size, the user chose.
//!
//! Both write only through the store's single [`skrynia_store::Writer`], at background priority, and do
//! their slow reading outside it, so the interface never waits for them.

pub mod arrange;
pub mod dates;
pub mod dupmodel;
pub mod dups;
pub mod emptying;
pub mod import;
pub mod media;
pub mod names;
pub mod places;
pub mod pytime;
pub mod sniff;
pub mod trash;

pub use import::{import_folder, store, ImportStats, Origin, Progress, Source};
