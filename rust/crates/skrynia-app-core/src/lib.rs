//! What the Скриня window asks of the Rust core. The Tauri shell (`skrynia-app`) is a thin layer over
//! this crate, so everything here is tested without a window.
//!
//! - [`Core`]: an open archive (its single writer, readers on demand) and its data folder;
//! - [`browse`]: the archive at a glance, search, one file with all that is known of it;
//! - [`slices`]: the label filter («і», «або», «без»), label aliases in notes, saved slices;
//! - [`people`]: the face groups and naming one (the user's statement);
//! - [`work`]: the background work (reading files, text, faces, speech, playback copies) on its own
//!   thread, with pause and progress;
//! - [`device`]: the device check, its proposal of models for each job, and what the user confirmed;
//! - [`dictate`]: the dictation window's sound (the microphone, resampled to 16 kHz) and its session.
//!
//! The window never waits on any of it: the shell runs each call off its own thread, writes go through
//! the single writer with the user's first, and long work reports through events.

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use skrynia_import::import;
use skrynia_store::{Archive, Priority, Writer};

pub mod browse;
pub mod describe;
pub mod device;
pub mod dictate;
pub mod install;
pub mod merge;

pub mod pages;
pub mod people;
pub mod power;
pub mod slices;
pub mod story;
pub mod work;

/// An error for the user, in their language.
pub type Res<T> = Result<T, String>;

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// An open archive.
pub struct Core {
    pub data: PathBuf,
    writer: Writer,
}

impl Core {
    /// The archive file of a data folder.
    pub fn db(data: &Path) -> PathBuf {
        data.join("skrynia.sqlite")
    }

    /// Open the archive in a data folder (only the schema version the core knows).
    pub fn open(data: &Path) -> Res<Core> {
        let path = Self::db(data);
        if !path.is_file() {
            return Err(format!(
                "у {} немає архіву (skrynia.sqlite)",
                data.display()
            ));
        }
        let archive = Archive::open(&path).map_err(|e| match e {
            skrynia_store::Error::SchemaVersion { found, expected } => {
                schema_message(found, expected)
            }
            e => err(e),
        })?;
        let writer = Writer::start(archive);
        // work cut off when the window closed goes back to the queue (it would never be done otherwise)
        writer
            .submit(Priority::User, skrynia_store::queue::requeue_interrupted)
            .wait()
            .map_err(err)?;
        Ok(Core {
            data: data.to_path_buf(),
            writer,
        })
    }

    /// Bring the archive of a data folder from schema 8 up to the current schema, only when the user asks:
    /// a full copy of its database is written next to it first. Answers `{from, to, backup}` (no backup
    /// when it was already current).
    pub fn upgrade(data: &Path) -> Res<serde_json::Value> {
        let path = Self::db(data);
        if !path.is_file() {
            return Err(format!(
                "у {} немає архіву (skrynia.sqlite)",
                data.display()
            ));
        }
        let done = skrynia_store::upgrade::upgrade(&path).map_err(|e| match e {
            skrynia_store::Error::SchemaVersion { found, expected } => {
                schema_message(found, expected)
            }
            e => err(e),
        })?;
        Ok(serde_json::json!({
            "from": done.from,
            "to": skrynia_store::SCHEMA_VERSION,
            "backup": done.backup.map(|p| p.display().to_string()),
        }))
    }

    /// Open the archive in a data folder, or make a new empty one there (with its originals inside it).
    pub fn open_or_create(data: &Path) -> Res<Core> {
        let path = Self::db(data);
        if !path.exists() {
            std::fs::create_dir_all(data).map_err(err)?;
            let mut archive = Archive::create(&path).map_err(err)?;
            archive
                .ensure_defaults(&data.join("Оригінали"))
                .map_err(err)?;
        }
        Self::open(data)
    }

    /// Bring the files of a folder into the archive (copies into its originals; reading them is the
    /// background work's). Refused for a copy of the real archive whose originals lie elsewhere.
    /// `progress` gets (files done, files found).
    pub fn import(
        &self,
        folder: &Path,
        progress: impl FnMut(usize, usize),
    ) -> Res<serde_json::Value> {
        self.import_into(folder, None, progress)
    }

    /// [`Core::import`], with new files put in the archive's folder `into` (`""`: its top) under their own
    /// names, the folder itself by its name with everything under it as it was. `None`: the old layout
    /// by year and month.
    pub fn import_into(
        &self,
        folder: &Path,
        into: Option<&str>,
        progress: impl FnMut(usize, usize),
    ) -> Res<serde_json::Value> {
        self.check_volume()?;
        let mut progress = progress;
        let s = import::import_folder_into(&self.writer, &self.data, folder, into, |p| {
            tell(&mut progress, p)
        })
        .map_err(err)?;
        Ok(stats_json(&s))
    }

    /// Bring files and folders picked together (dropped on the window or chosen in its dialog) into the
    /// archive as one batch, the same way as a folder.
    pub fn import_paths(
        &self,
        paths: &[std::path::PathBuf],
        into: Option<&str>,
        progress: impl FnMut(usize, usize),
    ) -> Res<serde_json::Value> {
        self.check_volume()?;
        let mut progress = progress;
        let s = import::import_paths(&self.writer, &self.data, paths, into, |p| {
            tell(&mut progress, p)
        })
        .map_err(err)?;
        Ok(stats_json(&s))
    }

    fn check_volume(&self) -> Res<()> {
        let (_, volume) = import::volume_path(&self.reader()?, None).map_err(err)?;
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if !real(&volume).starts_with(real(&self.data)) {
            return Err(format!(
                "оригінали цього архіву лежать поза папкою даних ({}). Імпорт у копію справжнього \
                 архіву писав би в справжні оригінали, тому тут він заборонений.",
                volume.display()
            ));
        }
        Ok(())
    }

    /// The preview of moving the old year/month folders into the archive's top under the files' own
    /// names: how many files, from which folders, which get ` (2)`. Changes nothing.
    pub fn to_root_preview(&self) -> Res<serde_json::Value> {
        self.check_volume()?;
        let plan = skrynia_import::arrange::plan_to_root(&self.reader()?).map_err(err)?;
        Ok(plan.to_json())
    }

    /// Move them, on the user's word after the preview. `expected` is the number of files the preview
    /// showed; if the archive changed since, nothing moves and the user is asked to look again. All or
    /// nothing (see `skrynia_import::arrange::apply`).
    pub fn to_root_apply(&self, expected: usize) -> Res<serde_json::Value> {
        self.check_volume()?;
        let plan = skrynia_import::arrange::plan_to_root(&self.reader()?).map_err(err)?;
        if plan.moves.len() != expected {
            return Err(format!(
                "з часу перегляду архів змінився (тепер файлів до перекладання {}): подивись перелік ще раз",
                plan.moves.len()
            ));
        }
        let done = skrynia_import::arrange::apply(&self.writer, &plan).map_err(err)?;
        Ok(serde_json::json!({"moved": done.moved, "folders_removed": done.folders_removed}))
    }

    /// The single writer.
    pub fn writer(&self) -> &Writer {
        &self.writer
    }

    /// A reading connection of its own (reading never waits on writing).
    pub fn reader(&self) -> Res<Connection> {
        Archive::reader(Self::db(&self.data)).map_err(err)
    }
}

fn tell(progress: &mut impl FnMut(usize, usize), p: import::Progress) {
    match p {
        import::Progress::Found { files } => progress(0, files),
        import::Progress::Files { done, total, .. } => progress(done, total),
        _ => {}
    }
}

fn stats_json(s: &import::ImportStats) -> serde_json::Value {
    serde_json::json!({
        "batch": s.batch, "files": s.files, "new": s.new, "copies": s.copies, "unchanged": s.unchanged,
        "errors": s.errors, "error_list": s.error_list.iter().take(20).collect::<Vec<_>>(),
    })
}

/// Why an archive cannot be opened; «Оновити архів» in the text tells the window to offer the upgrade.
pub fn schema_message(found: i64, expected: i64) -> String {
    if found == skrynia_store::upgrade::PREVIOUS_VERSION {
        format!(
            "архів має схему {found}, а програма працює зі схемою {expected}. Його можна оновити кнопкою \
             «Оновити архів»: спершу поруч буде записано повну копію бази, тоді архів оновиться."
        )
    } else {
        format!(
            "архів має версію схеми {found}, а програма працює лише з версією {expected}. Старіший архів \
             спершу треба перевести на мітки з UUID у Python-версії (migrate-labels)."
        )
    }
}

#[cfg(test)]
mod open_tests {
    use super::*;

    /// A file whose reading was cut off when the window closed is read after the next start.
    #[test]
    fn interrupted_work_goes_back_to_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open_or_create(dir.path()).unwrap();
        core.writer()
            .submit(Priority::User, |con| {
                skrynia_store::queue::enqueue(con, "parse", "abc", None, 10)?;
                con.execute("UPDATE tasks SET state='running', started_at=datetime('now')", [])?;
                Ok(())
            })
            .wait()
            .unwrap();
        drop(core);
        let core = Core::open(dir.path()).unwrap();
        let state: String = core
            .reader()
            .unwrap()
            .query_row("SELECT state FROM tasks WHERE file_id='abc'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(state, "queued");
    }
}
