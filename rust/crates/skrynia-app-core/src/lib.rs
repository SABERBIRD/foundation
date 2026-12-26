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
//! - [`emptying`]: when files leave the bin for good;
//! - [`dictate`]: the dictation window's sound (the microphone, resampled to 16 kHz) and its session.
//!
//! The window never waits on any of it: the shell runs each call off its own thread, writes go through
//! the single writer with the user's first, and long work reports through events.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

use rusqlite::Connection;
use skrynia_home::{Home, Layout};
use skrynia_import::import;
use skrynia_store::{Archive, Priority, Writer};

pub mod browse;
pub mod conflicts;
pub mod describe;
pub mod device;
pub mod dictate;
pub mod emptying;
pub mod install;
pub mod many;
pub mod merge;

pub mod pages;
pub mod people;
pub mod place;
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
    /// The space: the user's folder.
    pub data: PathBuf,
    /// The folder of its database and previews on this device (the space itself in the older layout).
    pub store: PathBuf,
    /// Where the models, the tools and the device's choice are read from ([`Core::tools`]).
    tools: RwLock<PathBuf>,
    /// Where the data was found when the space opened, and what moves still ([`place`]).
    pub place: place::Place,
    /// The journal of every change in the space (docs/journal.md); none in the older layout and for tools.
    changes: Option<skrynia_changes::Changes>,
    writer: Writer,
    /// Changes made outside the writer (label notes, slices, stories kept as files): see [`Core::touch`].
    touched: AtomicU64,
    /// Pages already read, each with the [`Core::generation`] it was read at (see [`Core::memo`]).
    kept: Mutex<HashMap<String, (u64, serde_json::Value)>>,
    /// The archive's findings as last collected, with the generation they were collected at: opening one
    /// finding, or a page of them, reads them from here instead of collecting every finding again.
    found: Mutex<Option<(u64, std::sync::Arc<skrynia_review::findings::Findings>)>>,
}

/// How many read pages [`Core::memo`] keeps; past it the oldest are forgotten.
const KEPT_PAGES: usize = 64;

impl Core {
    /// The archive file in a folder: the space's folder on the device, or a data folder with everything in it.
    pub fn db(store: &Path) -> PathBuf {
        store.join(skrynia_home::DB)
    }

    /// Open the archive of a data folder that keeps everything inside it (only the schema version the core
    /// knows). The window opens spaces with [`Core::open_at`].
    pub fn open(data: &Path) -> Res<Core> {
        Self::open_layout(Layout::inside(data))
    }

    /// Open the space in a folder with its data on this device: an older layout moves out of the folder
    /// first, a folder new to this device gets a database from the copy kept in it (docs/decisions.md, "The
    /// database, previews and models live on the device"). `progress` gets the bytes of a database moved.
    pub fn open_at(data: &Path, home: &Home, progress: &mut dyn FnMut(u64, u64)) -> Res<Core> {
        match skrynia_home::settle_with(data, home, Some(&skrynia_changes::Journals(home)), progress)? {
            Some(l) => Self::open_with_journal(l, home),
            None => Err(no_archive(data)),
        }
    }

    /// [`Core::open_at`], or a new empty space there: its files in the folder, its database on the device.
    pub fn open_or_create_at(data: &Path, home: &Home, progress: &mut dyn FnMut(u64, u64)) -> Res<Core> {
        let journals = skrynia_changes::Journals(home);
        if let Some(l) = skrynia_home::settle_with(data, home, Some(&journals), progress)? {
            return Self::open_with_journal(l, home);
        }
        let l = skrynia_home::fresh(data, home)?;
        let mut archive = Archive::create(l.db()).map_err(err)?;
        archive.ensure_defaults(&data.join("Оригінали")).map_err(err)?;
        drop(archive);
        Self::open_with_journal(l, home)
    }

    /// Every change from here on is written down in the space's journal, when its data is on the device.
    fn open_with_journal(layout: Layout, home: &Home) -> Res<Core> {
        let mut core = Self::open_layout(layout)?;
        if core.place.layout.id.is_some() {
            core.changes = Some(skrynia_changes::Changes::start(&core.writer, &core.data, home)?);
        }
        Ok(core)
    }

    fn open_layout(layout: Layout) -> Res<Core> {
        let data = layout.space.as_path();
        let path = layout.db();
        if !path.is_file() {
            return Err(no_archive(data));
        }
        let archive = Archive::open(&path).map_err(|e| match e {
            skrynia_store::Error::SchemaVersion { found, expected } => {
                schema_message(found, expected)
            }
            e => err(e),
        })?;
        if !layout.fresh {
            // the database on the device has opened at a later start than its move: the old one goes
            skrynia_home::dbmove::forget_old(data, &layout.store);
        }
        let writer = Writer::start(archive);
        // what he answered about copies lay in a file of the space before schema 11
        let folder = data.to_path_buf();
        writer
            .submit(Priority::User, move |con| skrynia_import::dupmodel::take_file(con, &folder))
            .wait()
            .map_err(err)?;
        // work cut off when the window closed goes back to the queue (it would never be done otherwise)
        writer
            .submit(Priority::User, skrynia_store::queue::requeue_interrupted)
            .wait()
            .map_err(err)?;
        // an archive moved to another folder or disk: its originals are found next to it again
        let _ = skrynia_import::arrange::fix_moved_originals(&writer, data);
        Ok(Core {
            data: data.to_path_buf(),
            store: layout.store.clone(),
            tools: RwLock::new(layout.tools.clone()),
            place: place::Place::new(layout),
            changes: None,
            writer,
            touched: AtomicU64::new(0),
            kept: Mutex::new(HashMap::new()),
            found: Mutex::new(None),
        })
    }

    /// The archive file of a space, wherever it is now.
    fn found(data: &Path, home: Option<&Home>) -> PathBuf {
        home.and_then(|h| skrynia_home::locate(data, h))
            .map_or_else(|| Self::db(data), |l| l.db())
    }

    /// Where the models, the tools and the device's choice are read from now: one folder for every space of
    /// the device, or the space's own until they have moved.
    pub fn tools(&self) -> PathBuf {
        self.tools.read().unwrap().clone()
    }

    /// Bring the archive of a data folder from schema 8 up to the current schema, only when the user asks:
    /// a full copy of its database is written next to it first. Answers `{from, to, backup}` (no backup
    /// when it was already current).
    pub fn upgrade(data: &Path, home: Option<&Home>) -> Res<serde_json::Value> {
        let path = Self::found(data, home);
        if !path.is_file() {
            return Err(no_archive(data));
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

    /// How many files of an archive (of this schema or the previous one) lie in old year/month folders,
    /// read without opening it for work; 0 when that cannot be read.
    pub fn old_folders(data: &Path, home: Option<&Home>) -> usize {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        Connection::open_with_flags(Self::found(data, home), flags)
            .ok()
            .and_then(|con| skrynia_import::arrange::dated_files(&con).ok())
            .unwrap_or(0)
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

    /// Add files and folders as the window does: everything with no clash goes in, and each file that
    /// clashes with the archive comes back as a question (`questions`) for [`conflicts::answer`].
    pub fn add_paths(
        &self,
        paths: &[std::path::PathBuf],
        into: &str,
        progress: impl FnMut(usize, usize),
    ) -> Res<serde_json::Value> {
        self.check_volume()?;
        let mut progress = progress;
        let s = import::import_paths_asking(&self.writer, &self.data, paths, into, |p| {
            tell(&mut progress, p)
        })
        .map_err(err)?;
        Ok(conflicts::stats_with_questions(&s))
    }

    fn check_volume(&self) -> Res<()> {
        if !self.own_originals()? {
            return Err("Оригінали цього архіву лежать в іншій папці: це копія архіву. Додавати файли \
                        можна лише в самому архіві."
                .into());
        }
        Ok(())
    }

    /// Whether the originals lie inside the data folder: a copy of an archive whose originals are
    /// elsewhere must not move or add files there.
    fn own_originals(&self) -> Res<bool> {
        let (_, volume) = import::volume_path(&self.reader()?, None).map_err(err)?;
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        Ok(real(&volume).starts_with(real(&self.data)))
    }

    /// The files still in the old year/month folders: `{files, missing, resume, copy}`. `resume`: a run
    /// was cut off or left files another program held, and goes on by itself; `copy`: the originals of
    /// this archive lie elsewhere, so nothing moves here. Changes nothing.
    pub fn to_root_state(&self) -> Res<serde_json::Value> {
        let s = skrynia_import::arrange::state(&self.reader()?).map_err(err)?;
        Ok(serde_json::json!({
            "files": s.files,
            "missing": s.missing,
            "resume": s.resume(),
            "copy": !self.own_originals()?,
        }))
    }

    /// The names the files would get at the top (for the command line). Changes nothing.
    pub fn to_root_preview(&self) -> Res<serde_json::Value> {
        let plan = skrynia_import::arrange::plan_to_root(&self.reader()?).map_err(err)?;
        Ok(plan.to_json())
    }

    /// Move the files of the old year/month folders to the archive's top under their own names, a group
    /// at a time; a run cut off before is finished first (see `skrynia_import::arrange`). `progress`
    /// gets (files done, files in all).
    pub fn to_root_run(&self, progress: impl FnMut(usize, usize)) -> Res<serde_json::Value> {
        if !self.own_originals()? {
            return Err("Оригінали цього архіву лежать в іншій папці: це копія архіву. Перекласти \
                        файли можна лише в самому архіві."
                .into());
        }
        let done = skrynia_import::arrange::run(&self.writer, progress).map_err(err)?;
        Ok(done.to_json())
    }

    /// The journal of changes, when the space keeps one here.
    pub fn changes(&self) -> Option<&skrynia_changes::Changes> {
        self.changes.as_ref()
    }

    /// The single writer.
    pub fn writer(&self) -> &Writer {
        &self.writer
    }

    /// A reading connection of its own (reading never waits on writing).
    /// A number that changes whenever anything the window shows may have changed: every write through
    /// the writer, and every change kept outside the database ([`Core::touch`]). The window asks for it
    /// to know which of its prepared pages are out of date.
    pub fn generation(&self) -> u64 {
        self.writer.generation() + self.touched.load(Ordering::SeqCst)
    }

    /// Note a change the writer does not see (a file of the data folder the user changed through the
    /// window), so pages read before it are read again.
    pub fn touch(&self) {
        self.touched.fetch_add(1, Ordering::SeqCst);
    }

    /// A page read once and kept while nothing changed: the same `key` at the same [`Core::generation`]
    /// answers at once, without reading the archive again. Heavy pages (the findings, the face groups)
    /// then cost nothing when the window opens them again or prepares them in the background.
    pub fn memo(
        &self,
        key: &str,
        read: impl FnOnce() -> Res<serde_json::Value>,
    ) -> Res<serde_json::Value> {
        let at = self.generation();
        if let Some((g, v)) = self.kept.lock().unwrap().get(key) {
            if *g == at {
                return Ok(v.clone());
            }
        }
        let v = read()?;
        // a write that ended while the page was read makes it out of date at once
        let mut kept = self.kept.lock().unwrap();
        if kept.len() >= KEPT_PAGES {
            kept.retain(|_, (g, _)| *g == at);
            if kept.len() >= KEPT_PAGES {
                kept.clear();
            }
        }
        kept.insert(key.to_owned(), (at, v.clone()));
        Ok(v)
    }

    /// All findings of the archive (files of hidden labels left out), collected once per generation.
    pub fn findings(&self) -> Res<std::sync::Arc<skrynia_review::findings::Findings>> {
        let at = self.generation();
        if let Some((g, f)) = self.found.lock().unwrap().as_ref() {
            if *g == at {
                return Ok(f.clone());
            }
        }
        let con = self.reader()?;
        let hidden = skrynia_review::findings::hidden(&con).map_err(err)?;
        let f = std::sync::Arc::new(skrynia_review::findings::collect(&con, &hidden).map_err(err)?);
        *self.found.lock().unwrap() = Some((at, f.clone()));
        Ok(f)
    }

    pub fn reader(&self) -> Res<Connection> {
        Archive::reader(self.writer.path()).map_err(err)
    }
}

fn no_archive(data: &Path) -> String {
    format!("у {} немає архіву (skrynia.sqlite)", data.display())
}

fn tell(progress: &mut impl FnMut(usize, usize), p: import::Progress) {
    match p {
        import::Progress::Found { files } => progress(0, files),
        import::Progress::Files { done, total, .. } => progress(done, total),
        _ => {}
    }
}

pub(crate) fn stats_json(s: &import::ImportStats) -> serde_json::Value {
    serde_json::json!({
        "batch": s.batch, "files": s.files, "new": s.new, "copies": s.copies, "unchanged": s.unchanged,
        "errors": s.errors, "error_list": s.error_list.iter().take(20).collect::<Vec<_>>(),
    })
}

/// Why an archive cannot be opened; «Оновити архів» in the text tells the window to offer the upgrade.
pub fn schema_message(found: i64, expected: i64) -> String {
    if skrynia_store::upgrade::upgradable(found) {
        format!(
            "архів має схему {found}, а програма працює зі схемою {expected}. Його можна оновити кнопкою \
             «Оновити архів»: спершу поруч буде записано повну копію бази, тоді архів оновиться."
        )
    } else {
        format!(
            "цей архів створила дуже стара версія Скрині (схема {found}, а тут {expected}), тож тут він \
             поки не відкривається."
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
                con.execute(
                    "UPDATE tasks SET state='running', started_at=datetime('now')",
                    [],
                )?;
                Ok(())
            })
            .wait()
            .unwrap();
        drop(core);
        let core = Core::open(dir.path()).unwrap();
        let state: String = core
            .reader()
            .unwrap()
            .query_row("SELECT state FROM tasks WHERE file_id='abc'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(state, "queued");
    }
}
