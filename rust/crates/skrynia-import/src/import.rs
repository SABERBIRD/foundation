//! Import of a folder (`importer.py`): a copy in the archive filed by date and its SHA-256 in one pass,
//! exact duplicates stored once, and where every file came from.
//!
//! The source is only read; nothing in it is moved or deleted. The content is not read here: every new file
//! gets a `parse` task in the queue.
//!
//! The slow part, reading and copying the bytes, happens on the importing thread. Only the short database
//! part of each file is a job for the [`Writer`], at background priority, so the user's own changes go
//! first even in the middle of a large import.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use indexmap::IndexMap;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use skrynia_store::labels::{self, Assign};

/// Reading a new voice note (kind `audio`) goes before everything else in the queue, so its speech is
/// queued at once and read before videos (see the background work's light steps).
pub const VOICE_PARSE_PRIORITY: i64 = 5;
use skrynia_store::{journal, now, queue, Archive, Error, Priority, Result, Writer};

use crate::dates::{self, DateSource};
use crate::names;
use crate::pytime;
use crate::sniff::{kind_of, sniff};

/// File names that are never imported (system clutter).
pub const SKIP_NAMES: &[&str] = &[
    "thumbs.db",
    "desktop.ini",
    ".ds_store",
    "icon\r",
    ".nomedia",
    "picasa.ini",
    ".picasa.ini",
];
const CHUNK: usize = 1 << 20;

/// Files that make a folder a programming project (Visual Studio, Python, Node, Unity …). A project is
/// kept whole: its files get the project's label and stay out of events, duplicates and model descriptions.
pub const PROJECT_FILES: &[&str] = &[
    "package.json",
    "pyproject.toml",
    "setup.py",
    "cargo.toml",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "cmakelists.txt",
    "gemfile",
    "composer.json",
    "requirements.txt",
    "makefile",
];
pub const PROJECT_EXT: &[&str] = &[
    ".sln",
    ".csproj",
    ".vcxproj",
    ".fsproj",
    ".vbproj",
    ".uproject",
    ".xcodeproj",
    ".pro",
];
pub const PROJECT_DIRS: &[&str] = &[".git", ".vs", ".idea", ".vscode", "ProjectSettings"];
/// Generated folders a build or an install makes again: not imported inside a project.
pub const REGEN_DIRS: &[&str] = &[
    "node_modules",
    "bin",
    "obj",
    "__pycache__",
    "venv",
    "env",
    ".venv",
    "build",
    "dist",
    "target",
    "packages",
    "library",
    "temp",
    "logs",
    ".gradle",
    ".pytest_cache",
    ".mypy_cache",
];
/// Generated folders that are skipped anywhere.
pub const REGEN_ANYWHERE: &[&str] = &["node_modules", "__pycache__"];

/// `is_project_dir`.
pub fn is_project_dir(dirnames: &[String], filenames: &[String]) -> bool {
    let low: Vec<String> = filenames.iter().map(|f| f.to_lowercase()).collect();
    low.iter().any(|f| PROJECT_FILES.contains(&f.as_str()))
        || low
            .iter()
            .any(|f| PROJECT_EXT.iter().any(|e| f.ends_with(e)))
        || dirnames.iter().any(|d| PROJECT_DIRS.contains(&d.as_str()))
        || dirnames
            .iter()
            .any(|d| d.to_lowercase().ends_with(".xcodeproj"))
}

/// What happened during an import (also stored with the batch, in the Python form).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportStats {
    pub batch: i64,
    pub files: usize,
    /// Stored in the archive for the first time.
    pub new: usize,
    /// The same bytes were already in the archive; only where this copy was is recorded.
    pub copies: usize,
    /// Already imported from the same path with the same size and time; not read again.
    pub unchanged: usize,
    pub errors: usize,
    pub bytes_new: u64,
    pub error_list: Vec<String>,
    /// Folders where the file times are the time of copying, not of taking.
    pub mtime_unreliable: Vec<String>,
    /// Project folders (relative path → name), kept whole.
    pub projects: IndexMap<String, String>,
    pub skipped_regen_dirs: usize,
    pub seconds: f64,
    /// Files not put in the archive yet because they clash with what is there (only when adding asks):
    /// the window asks the user about each (docs/decisions.md, «The same file twice»).
    pub questions: Vec<Question>,
}

/// A file that clashes with the archive, waiting for the user's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// `name`: the place has a file of other content; `same`: the place has this very file;
    /// `elsewhere`: the content lies in another folder; `bin`: the content lies in the bin.
    pub kind: &'static str,
    /// The file to add, as found.
    pub source: String,
    pub name: String,
    pub rel: String,
    pub mtime: Option<f64>,
    pub ctime: Option<f64>,
    pub batch: i64,
    /// Where it would go in the volume.
    pub place: String,
    pub new_id: String,
    pub size: u64,
    /// The file already there (for `name` from a file the archive does not know: empty).
    pub existing: String,
    /// Where that file lies.
    pub existing_place: String,
}

impl Question {
    pub fn to_json(&self) -> Value {
        json!({
            "kind": self.kind, "source": self.source, "name": self.name, "rel": self.rel,
            "mtime": self.mtime, "ctime": self.ctime, "batch": self.batch, "place": self.place,
            "new_id": self.new_id, "size": self.size, "existing": self.existing,
            "existing_place": self.existing_place,
        })
    }
}

impl ImportStats {
    /// The stats as the Python code stores them in `batches.stats`.
    pub fn to_json(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("files".into(), json!(self.files));
        m.insert("new".into(), json!(self.new));
        m.insert("copies".into(), json!(self.copies));
        m.insert("unchanged".into(), json!(self.unchanged));
        m.insert("errors".into(), json!(self.errors));
        m.insert("bytes_new".into(), json!(self.bytes_new));
        if !self.error_list.is_empty() {
            m.insert("error_list".into(), json!(self.error_list));
        }
        m.insert("mtime_unreliable".into(), json!(self.mtime_unreliable));
        m.insert(
            "projects".into(),
            Value::Object(
                self.projects
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::from(v.clone())))
                    .collect(),
            ),
        );
        m.insert("skipped_regen_dirs".into(), json!(self.skipped_regen_dirs));
        m.insert("seconds".into(), json!(self.seconds));
        m
    }
}

/// What the importer tells the interface while it works. It never waits for the interface.
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Found {
        files: usize,
    },
    Files {
        done: usize,
        total: usize,
        new: usize,
        copies: usize,
        unchanged: usize,
    },
    FileError {
        path: String,
        message: String,
    },
    Projects {
        names: Vec<String>,
        skipped_regen_dirs: usize,
    },
}

/// Where a file's bytes come from: a file on disk, or bytes already in memory (an attachment, a file
/// inside an archive).
#[derive(Debug, Clone, Copy)]
pub enum Source<'a> {
    Path(&'a Path),
    Bytes(&'a [u8]),
}

/// Everything [`store`] records about where a file was found.
#[derive(Debug, Clone)]
pub struct Origin<'a> {
    /// The file's own name; its extension is the stored file's extension.
    pub name: &'a str,
    /// The full path it was found at.
    pub origin_path: &'a str,
    /// The path relative to the imported folder, starting with the folder's name.
    pub rel: &'a str,
    pub mtime: Option<f64>,
    pub ctime: Option<f64>,
    pub batch_id: i64,
    /// For a file found inside another file (an attachment).
    pub parent_file_id: Option<&'a str>,
    /// The volume to store into; the first originals volume when not given.
    pub volume_id: Option<i64>,
    /// Where a new file goes in the volume, with its own name (`Поїздка/IMG_1.jpg`; a name already taken
    /// by other bytes gets ` (2)`). `None`: the old layout, a folder of its year and month and a name of
    /// its date (`2025/03/2025-03-04_120000_ab12.jpg`).
    pub place: Option<&'a str>,
}

/// `volume_path`: the id and folder of the volume new files go to.
pub fn volume_path(con: &Connection, volume_id: Option<i64>) -> Result<(i64, PathBuf)> {
    let row: (i64, String) = match volume_id {
        None => con.query_row(
            "SELECT id, path FROM volumes WHERE role='originals' ORDER BY id LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?,
        Some(id) => con.query_row("SELECT id, path FROM volumes WHERE id=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?,
    };
    Ok((row.0, PathBuf::from(row.1)))
}

/// `file_path`: where the archive keeps a file.
pub fn file_path(con: &Connection, file_id: &str) -> Result<Option<PathBuf>> {
    Ok(con
        .query_row(
            "SELECT v.path, l.rel_path FROM locations l JOIN volumes v ON v.id=l.volume_id
             WHERE l.file_id=? ORDER BY l.volume_id LIMIT 1",
            [file_id],
            |r| Ok(PathBuf::from(r.get::<_, String>(0)?).join(r.get::<_, String>(1)?)),
        )
        .optional()?)
}

/// `sha256_file`.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Copy and hash in one pass; the copy is synced to disk before it counts.
fn copy_hash(source: Source, tmp: &Path) -> io::Result<(String, u64)> {
    if let Some(parent) = tmp.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut out = File::create(tmp)?;
    let mut h = Sha256::new();
    let mut size = 0u64;
    match source {
        Source::Bytes(data) => {
            for chunk in data.chunks(CHUNK) {
                h.update(chunk);
                out.write_all(chunk)?;
                size += chunk.len() as u64;
            }
        }
        Source::Path(path) => {
            let mut f = File::open(path)?;
            let mut buf = vec![0; CHUNK];
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                h.update(&buf[..n]);
                out.write_all(&buf[..n])?;
                size += n as u64;
            }
        }
    }
    out.flush()?;
    out.sync_all()?;
    Ok((hex(&h.finalize()), size))
}

pub(crate) fn make_read_only(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o444));
    }
    #[cfg(not(unix))]
    {
        if let Ok(meta) = fs::metadata(path) {
            let mut p = meta.permissions();
            p.set_readonly(true);
            let _ = fs::set_permissions(path, p);
        }
    }
}

fn date_error() -> Error {
    Error::Io(io::Error::new(
        io::ErrorKind::InvalidData,
        "the file's date is outside the range of dates",
    ))
}

/// Record the content of a file that lies in the space already, and queue its reading. Its place is the
/// caller's to record.
pub fn known_file(
    con: &Connection,
    fid: &str,
    path: &Path,
    size: u64,
    batch: Option<i64>,
    added: &str,
) -> Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = names::splitext_ext(&name).to_lowercase();
    let sniffed = sniff(path, &ext);
    let kind = kind_of(&sniffed);
    con.execute(
        "INSERT INTO files(id, size, ext, sniffed, kind, owner_id, batch_id, added_at)
         VALUES(?,?,?,?,?,1,?,?)",
        params![fid, size as i64, ext, sniffed, kind, batch, added],
    )?;
    let space = labels::personal_space(con, 1)?;
    labels::assign(con, fid, &space, "user", &Assign { model: "owner", ..Assign::default() })?;
    // voice notes are read first (as `skrynia_parse::parse::VOICE_PRIORITY`): short, and awaited
    let priority = if kind == "audio" { VOICE_PARSE_PRIORITY } else { 10 };
    queue::enqueue(con, "parse", fid, None, priority)
}

/// The number of a new batch: by the clock, so that batches of two devices never have one number
/// (docs/journal.md), and always past the last one.
fn batch_id(con: &Connection) -> Result<i64> {
    let last: i64 = con.query_row("SELECT coalesce(max(id),0) FROM batches", [], |r| r.get(0))?;
    Ok(((now_ts() * 1000.0) as i64).max(last + 1))
}

/// The database part of storing one file; runs as one writer job.
#[allow(clippy::too_many_arguments)]
fn record(
    con: &Connection,
    fid: &str,
    size: u64,
    tmp: &Path,
    vid: i64,
    vroot: &Path,
    date: Option<(chrono::NaiveDateTime, DateSource)>,
    date_path: &Path,
    origin: &OwnedOrigin,
) -> Result<bool> {
    let t = now();
    // in the archive already, and whether it is missing from the folder (docs/journal.md)
    let exists: Option<bool> = con
        .query_row("SELECT json_extract(extra,'$.gone') IS NOT NULL FROM files WHERE id=?", [fid], |r| r.get(0))
        .optional()?;
    let is_new = exists != Some(false);
    if is_new {
        let ext = names::splitext_ext(&origin.name).to_lowercase();
        let (d, _source) = match date {
            Some(d) => d,
            None => {
                let mt = origin.mtime.unwrap_or_else(now_ts);
                dates::storage_date(date_path, &origin.name, &ext, mt).map_err(|_| date_error())?
            }
        };
        let sub = format!(
            "{}/{}/{}_",
            d.format("%Y"),
            d.format("%m"),
            d.format("%Y-%m-%d_%H%M%S")
        );
        // the n-th name to try: the date layout lengthens the id part, the own-name layout counts (2), (3)…
        let candidate = |n: usize| -> Option<String> {
            match &origin.place {
                None => (n == 0 || 4 * (n + 1) <= fid.len() + 3)
                    .then(|| format!("{sub}{}{ext}", &fid[..(4 * (n + 1)).min(fid.len())])),
                Some(place) if n == 0 => Some(place.clone()),
                Some(place) => {
                    let (dir, name) = match place.rsplit_once('/') {
                        Some((d, n)) => (format!("{d}/"), n),
                        None => (String::new(), place.as_str()),
                    };
                    let (stem, dot_ext) = match name.rfind('.') {
                        Some(i) if i > 0 => (&name[..i], &name[i..]),
                        _ => (name, ""),
                    };
                    (n < 10_000).then(|| format!("{dir}{stem} ({}){dot_ext}", n + 1))
                }
            }
        };
        let mut n = 0;
        let mut orphan = false;
        let rel_path = loop {
            let Some(rel_path) = candidate(n) else {
                return Err(Error::Io(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("no free name for {}", candidate(0).unwrap_or_default()),
                )));
            };
            let cand = vroot.join(&rel_path);
            if !cand.exists() {
                break rel_path;
            }
            // the file is there but not in the database: an earlier import stopped between copying and
            // recording, so the file already there is used rather than a second copy
            if cand.is_file() && fs::metadata(&cand)?.len() == size && sha256_file(&cand)? == fid {
                orphan = true;
                break rel_path;
            }
            n += 1;
        };
        let target = vroot.join(&rel_path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        if orphan {
            let _ = fs::remove_file(tmp);
        } else {
            fs::rename(tmp, &target)?;
        }
        make_read_only(&target); // originals are read-only
        if exists.is_some() {
            // it is here again, with everything he said about it
            con.execute(
                "UPDATE files SET trashed_at=NULL, batch_id=?, extra=json_remove(extra,'$.gone','$.became','$.trash_from')
                 WHERE id=?",
                params![origin.batch_id, fid],
            )?;
            con.execute("DELETE FROM locations WHERE file_id=?", [fid])?;
            queue::enqueue(con, "parse", fid, None, 10)?;
        } else {
            known_file(con, fid, &target, size, Some(origin.batch_id), &t)?;
        }
        con.execute(
            "INSERT INTO locations(file_id, volume_id, rel_path, verified_at) VALUES(?,?,?,?)",
            params![fid, vid, rel_path, t],
        )?;
        let mut data = Map::new();
        data.insert("from".into(), origin.origin_path.clone().into());
        data.insert("to".into(), rel_path.into());
        journal::log(
            con,
            "add",
            "file",
            &Value::from(fid),
            Some(&data),
            Some(origin.batch_id),
            Some(1),
        )?;
    } else {
        let _ = fs::remove_file(tmp);
    }
    let iso = |ts: Option<f64>| ts.filter(|t| *t != 0.0).and_then(pytime::iso_ts);
    let inserted = con.execute(
        "INSERT OR IGNORE INTO origins(file_id, batch_id, path, rel, mtime, ctime, parent_file_id, seen_at)
         VALUES(?,?,?,?,?,?,?,?)",
        params![
            fid,
            origin.batch_id,
            origin.origin_path,
            origin.rel,
            iso(origin.mtime),
            iso(origin.ctime),
            origin.parent_file_id,
            t
        ],
    )?;
    if !is_new && inserted > 0 {
        let mut data = Map::new();
        data.insert("from".into(), origin.origin_path.clone().into());
        journal::log(
            con,
            "copy-seen",
            "file",
            &Value::from(fid),
            Some(&data),
            Some(origin.batch_id),
            Some(1),
        )?;
        // a new origin gives new signals from the name and the path
        queue::enqueue(con, "parse", fid, None, 20)?;
    }
    Ok(is_new)
}

/// Remember where a copy of a file the archive already keeps came from (as an import does for it).
#[allow(clippy::too_many_arguments)]
pub fn add_origin(
    con: &Connection,
    fid: &str,
    batch: i64,
    path: &str,
    rel: &str,
    mtime: Option<f64>,
    ctime: Option<f64>,
) -> Result<()> {
    let iso = |ts: Option<f64>| ts.filter(|t| *t != 0.0).and_then(pytime::iso_ts);
    let inserted = con.execute(
        "INSERT OR IGNORE INTO origins(file_id, batch_id, path, rel, mtime, ctime, parent_file_id, seen_at)
         VALUES(?,?,?,?,?,?,NULL,?)",
        params![fid, batch, path, rel, iso(mtime), iso(ctime), now()],
    )?;
    if inserted > 0 {
        let mut data = Map::new();
        data.insert("from".into(), path.into());
        journal::log(con, "copy-seen", "file", &Value::from(fid), Some(&data), Some(batch), Some(1))?;
    }
    Ok(())
}

fn now_ts() -> f64 {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    d.as_secs_f64()
}

#[derive(Debug, Clone)]
struct OwnedOrigin {
    name: String,
    origin_path: String,
    rel: String,
    mtime: Option<f64>,
    ctime: Option<f64>,
    batch_id: i64,
    parent_file_id: Option<String>,
    place: Option<String>,
}

/// `store`: put one file (a path or bytes) into the archive. Returns its id and whether it is new.
///
/// `reader` is a read-only connection to the same archive.
pub fn store(
    writer: &Writer,
    reader: &Connection,
    source: Source,
    origin: &Origin,
) -> Result<(String, bool)> {
    let (vid, vroot) = volume_path(reader, origin.volume_id)?;
    let tmp = vroot
        .join(".incoming")
        .join(format!("{}.part", uuid::Uuid::new_v4().simple()));
    let outcome = store_with_tmp(writer, reader, source, origin, vid, &vroot, &tmp, false);
    if outcome.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    match outcome? {
        Stored::Done(fid, new) => Ok((fid, new)),
        Stored::Known(fid, _) => Ok((fid, false)),
    }
}

enum Stored {
    Done(String, bool),
    /// Asking: the content is already in the archive; nothing was stored.
    Known(String, u64),
}

#[allow(clippy::too_many_arguments)]
fn store_with_tmp(
    writer: &Writer,
    reader: &Connection,
    source: Source,
    origin: &Origin,
    vid: i64,
    vroot: &Path,
    tmp: &Path,
    ask: bool,
) -> Result<Stored> {
    let (fid, size) = copy_hash(source, tmp)?;
    // where the date is read from: the source file, or the copy for bytes from memory
    let date_path = match source {
        Source::Path(p) => p.to_path_buf(),
        Source::Bytes(_) => tmp.to_path_buf(),
    };
    // a file he deleted from the folder by hand and adds again is added like a new one
    let known = reader
        .query_row("SELECT 1 FROM files WHERE id=? AND json_extract(extra,'$.gone') IS NULL", [&fid], |_| Ok(()))
        .optional()?
        .is_some();
    if ask && known {
        let _ = fs::remove_file(tmp);
        return Ok(Stored::Known(fid, size));
    }
    // reading the date can take a moment (EXIF, video atoms), so it is done here, not in the writer
    let date = if known {
        None
    } else {
        let ext = names::splitext_ext(origin.name).to_lowercase();
        let mt = origin.mtime.unwrap_or_else(now_ts);
        Some(dates::storage_date(&date_path, origin.name, &ext, mt).map_err(|_| date_error())?)
    };
    let owned = OwnedOrigin {
        name: origin.name.to_string(),
        origin_path: origin.origin_path.to_string(),
        rel: origin.rel.to_string(),
        mtime: origin.mtime,
        ctime: origin.ctime,
        batch_id: origin.batch_id,
        parent_file_id: origin.parent_file_id.map(str::to_string),
        place: origin.place.map(str::to_string),
    };
    let (vroot, tmp_owned, fid_job) = (vroot.to_path_buf(), tmp.to_path_buf(), fid.clone());
    let is_new = writer
        .submit(Priority::Background, move |con| {
            record(
                con, &fid_job, size, &tmp_owned, vid, &vroot, date, &date_path, &owned,
            )
        })
        .wait()?;
    Ok(Stored::Done(fid, is_new))
}

/// `_unreliable_mtime_folders`: folders where the file times are the time the files were copied, not
/// taken: at least 10 files, and at least 80 % of them changed within 2 minutes.
pub fn unreliable_mtime_folders(entries: &[(String, f64)]) -> Vec<String> {
    let mut by_folder: IndexMap<&str, Vec<f64>> = IndexMap::new();
    for (rel, mt) in entries {
        let folder = rel.rsplit_once('/').map_or("", |(f, _)| f);
        by_folder.entry(folder).or_default().push(*mt);
    }
    let mut bad = Vec::new();
    for (folder, mts) in by_folder.iter_mut() {
        if mts.len() < 10 {
            continue;
        }
        mts.sort_by(f64::total_cmp);
        let need = ((mts.len() as f64 * 0.8) as usize).max(1);
        let mut j = 0;
        for i in 0..mts.len() {
            while mts[i] - mts[j] > 120.0 {
                j += 1;
            }
            if i - j + 1 >= need {
                bad.push((*folder).to_string());
                break;
            }
        }
    }
    bad
}

/// Python's `Path` order: by path parts, case-insensitive on Windows.
fn path_key(p: &Path) -> Vec<String> {
    p.components()
        .map(|c| {
            let s = c.as_os_str().to_string_lossy().into_owned();
            if cfg!(windows) {
                s.to_lowercase()
            } else {
                s
            }
        })
        .collect()
}

fn posix(p: &Path) -> String {
    p.components()
        .filter(|c| !matches!(c, std::path::Component::CurDir))
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn absolute(p: &Path) -> PathBuf {
    dunce::canonicalize(p).unwrap_or_else(|_| {
        std::env::current_dir()
            .map(|d| d.join(p))
            .unwrap_or_else(|_| p.to_path_buf())
    })
}

struct Walk {
    files: Vec<PathBuf>,
    projects: IndexMap<String, String>,
    skipped: usize,
}

/// `os.walk` top-down without following links into folders, pruned the way `import_folder` prunes it.
fn walk(root: &Path, data_dir: &Path) -> Walk {
    let root_name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut out = Walk {
        files: Vec::new(),
        projects: IndexMap::new(),
        skipped: 0,
    };
    let mut stack = vec![root.to_path_buf()];
    while let Some(dp) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dp) else {
            continue; // like os.walk: an unreadable folder is skipped
        };
        let mut dirnames = Vec::new();
        let mut filenames = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                break;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            // `is_dir` follows links, as `DirEntry.is_dir()` does in Python
            if fs::metadata(entry.path())
                .map(|m| m.is_dir())
                .unwrap_or(false)
            {
                dirnames.push(name);
            } else {
                filenames.push(name);
            }
        }
        if dp == data_dir || dp.starts_with(data_dir) {
            continue;
        }
        let rel_dir = {
            let inner = dp.strip_prefix(root).unwrap_or(Path::new(""));
            let inner = posix(inner);
            if inner.is_empty() {
                root_name.clone()
            } else {
                format!("{root_name}/{inner}")
            }
        };
        let mut inside = out
            .projects
            .keys()
            .find(|r| rel_dir == **r || rel_dir.starts_with(&format!("{r}/")))
            .cloned();
        if inside.is_none() && is_project_dir(&dirnames, &filenames) {
            let name = dp
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            out.projects.insert(rel_dir.clone(), name);
            inside = Some(rel_dir.clone());
        }
        let mut keep = Vec::new();
        for d in dirnames {
            let low = d.to_lowercase();
            if REGEN_ANYWHERE.contains(&low.as_str())
                || (inside.is_some() && REGEN_DIRS.contains(&low.as_str()))
            {
                out.skipped += 1;
                continue;
            }
            if d.starts_with('.') || d == "$RECYCLE.BIN" {
                continue;
            }
            keep.push(d);
        }
        for f in filenames {
            if SKIP_NAMES.contains(&f.to_lowercase().as_str())
                || f.starts_with("._")
                || f.starts_with("~$")
            {
                continue;
            }
            out.files.push(dp.join(f));
        }
        // depth first, in the order the folder listed them, like os.walk
        for d in keep.into_iter().rev() {
            let sub = dp.join(d);
            let is_link = fs::symlink_metadata(&sub)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false);
            if !is_link {
                stack.push(sub);
            }
        }
    }
    out
}

/// `import_folder`: import everything under `root` into the archive. `data_dir` is Скриня's own data
/// folder, which is never imported into itself.
pub fn import_folder(
    writer: &Writer,
    data_dir: &Path,
    root: &Path,
    progress: impl FnMut(Progress),
) -> Result<ImportStats> {
    import_folder_into(writer, data_dir, root, None, progress)
}

/// [`import_folder`], with new files put in the folder `into` of the volume (`""` is its top) under their
/// own names, the imported folder by its own name with everything under it; `None` is the date layout.
pub fn import_folder_into(
    writer: &Writer,
    data_dir: &Path,
    root: &Path,
    into: Option<&str>,
    progress: impl FnMut(Progress),
) -> Result<ImportStats> {
    let root = dunce::canonicalize(root)
        .ok()
        .filter(|p| p.is_dir())
        .ok_or_else(|| {
            Error::Io(io::Error::new(
                io::ErrorKind::NotFound,
                format!("Папки не знайдено: {}", root.display()),
            ))
        })?;
    let text = root.to_string_lossy().into_owned();
    import_sources(writer, data_dir, &text, &[root], into, false, progress)
}

/// Import files and folders picked together (dropped on the window or chosen in its file dialog) as one
/// batch: each folder with everything under it, each file by itself (its path in the archive starts with
/// the folder it lay in, as if that folder had been imported).
///
/// `into` is where new files go, as in [`import_folder_into`].
pub fn import_paths(
    writer: &Writer,
    data_dir: &Path,
    paths: &[PathBuf],
    into: Option<&str>,
    progress: impl FnMut(Progress),
) -> Result<ImportStats> {
    import_paths_with(writer, data_dir, paths, into, false, progress)
}

/// [`import_paths`] as the window adds files: a file that clashes with the archive (its name is taken in
/// the folder, or its content is already kept) is not put in yet but becomes a [`Question`] in the stats,
/// for the user to answer (docs/decisions.md, «The same file twice»). `into` must be given.
pub fn import_paths_asking(
    writer: &Writer,
    data_dir: &Path,
    paths: &[PathBuf],
    into: &str,
    progress: impl FnMut(Progress),
) -> Result<ImportStats> {
    import_paths_with(writer, data_dir, paths, Some(into), true, progress)
}

fn import_paths_with(
    writer: &Writer,
    data_dir: &Path,
    paths: &[PathBuf],
    into: Option<&str>,
    ask: bool,
    progress: impl FnMut(Progress),
) -> Result<ImportStats> {
    let mut found = Vec::new();
    for p in paths {
        match dunce::canonicalize(p) {
            Ok(c) if !found.contains(&c) => found.push(c),
            Ok(_) => {}
            Err(_) => {
                return Err(Error::Io(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Не знайдено: {}", p.display()),
                )))
            }
        }
    }
    if found.is_empty() {
        return Err(Error::Io(io::Error::new(
            io::ErrorKind::NotFound,
            "нічого не вибрано",
        )));
    }
    // the batch's root: the one folder, or the folder the picked things lie in
    let text = if found.len() == 1 && found[0].is_dir() {
        found[0].to_string_lossy().into_owned()
    } else {
        found[0]
            .parent()
            .unwrap_or(&found[0])
            .to_string_lossy()
            .into_owned()
    };
    import_sources(writer, data_dir, &text, &found, into, ask, progress)
}

/// A folder of the volume for new files, as the user gave it: `/` between its parts, no `..`, nothing
/// that leads out of the volume. `""` is the volume's top.
pub fn place_folder(folder: &str) -> Result<String> {
    let mut parts = Vec::new();
    for part in folder.split(['/', '\\']) {
        let part = part.trim();
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') || part.starts_with('.') {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("такої папки в архіві бути не може: {folder}"),
            )));
        }
        parts.push(part);
    }
    Ok(parts.join("/"))
}

fn import_sources(
    writer: &Writer,
    data_dir: &Path,
    root_text: &str,
    sources: &[PathBuf],
    into: Option<&str>,
    ask: bool,
    mut progress: impl FnMut(Progress),
) -> Result<ImportStats> {
    let into = match into {
        Some(f) => Some(place_folder(f)?),
        None => None,
    };
    let started = Instant::now();
    let data_dir = absolute(data_dir);
    let reader = Archive::reader(writer.path())?;
    let root_text = root_text.to_string();
    let batch = writer
        .submit(Priority::Background, move |con| {
            let batch = batch_id(con)?;
            con.execute(
                "INSERT INTO batches(id, kind, root, user_id, started_at) VALUES(?, 'import', ?, 1, ?)",
                params![batch, root_text, now()],
            )?;
            let mut data = Map::new();
            data.insert("root".into(), root_text.into());
            journal::log(
                con,
                "import-start",
                "batch",
                &Value::from(batch),
                Some(&data),
                Some(batch),
                Some(1),
            )?;
            Ok(batch)
        })
        .wait()?;

    // each file with the folder its path in the archive is counted from
    let mut work: Vec<(PathBuf, PathBuf, bool)> = Vec::new();
    let mut projects = IndexMap::new();
    let mut skipped = 0;
    for src in sources {
        if src.is_dir() {
            let w = walk(src, &data_dir);
            let mut files = w.files;
            files.sort_by_cached_key(|p| path_key(p));
            work.extend(files.into_iter().map(|f| (src.clone(), f, true)));
            projects.extend(w.projects);
            skipped += w.skipped;
        } else if src.starts_with(&data_dir) {
            // Скриня's own files are never imported into itself
        } else {
            let base = src.parent().map(Path::to_path_buf).unwrap_or_default();
            work.push((base, src.clone(), false));
        }
    }
    progress(Progress::Found { files: work.len() });

    let mut stats = ImportStats {
        batch,
        files: work.len(),
        ..ImportStats::default()
    };
    let mut entries = Vec::new();
    let total = work.len();
    for (i, (root, p, whole_folder)) in work.iter().enumerate() {
        let root_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match import_one(
            writer,
            &reader,
            root,
            &root_name,
            p,
            batch,
            into.as_deref(),
            *whole_folder,
            ask && into.is_some(),
            &mut entries,
        ) {
            Ok(Outcome::Unchanged) => stats.unchanged += 1,
            Ok(Outcome::New(size)) => {
                stats.new += 1;
                stats.bytes_new += size;
            }
            Ok(Outcome::Copy) => stats.copies += 1,
            Ok(Outcome::Asked(q)) => stats.questions.push(q),
            Err(e) => {
                // one broken file does not stop the import
                stats.errors += 1;
                stats.error_list.push(format!("{}: {e}", p.display()));
                progress(Progress::FileError {
                    path: p.to_string_lossy().into_owned(),
                    message: e.to_string(),
                });
            }
        }
        if (i + 1) % 50 == 0 || i + 1 == total {
            progress(Progress::Files {
                done: i + 1,
                total,
                new: stats.new,
                copies: stats.copies,
                unchanged: stats.unchanged,
            });
        }
    }
    stats.mtime_unreliable = unreliable_mtime_folders(&entries);
    stats.projects = projects;
    stats.skipped_regen_dirs = skipped;
    if !stats.projects.is_empty() {
        let mut names: Vec<String> = stats.projects.values().cloned().collect();
        names.sort();
        progress(Progress::Projects {
            names,
            skipped_regen_dirs: skipped,
        });
    }
    stats.seconds = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let mut stored = stats.to_json();
    // the archive folder new files went to: where each file of this batch belongs, also one whose same
    // bytes were already kept elsewhere (copy_places)
    if let Some(f) = &into {
        stored.insert("into".into(), json!(f));
        // files picked one by one go in by their own names, not under the folder they lay in
        let loose: Vec<String> = work
            .iter()
            .filter(|(_, _, whole)| !whole)
            .filter_map(|(_, p, _)| p.to_str().map(str::to_string))
            .collect();
        if !loose.is_empty() {
            stored.insert("loose".into(), json!(loose));
        }
    }
    // a batch that asked shows no «та сама, що в …» tiles: the user answered for each such file
    if ask {
        stored.insert("asked".into(), json!(true));
        stored.insert("questions".into(), json!(stats.questions.len()));
    }
    let mut logged = stored.clone();
    logged.remove("error_list");
    writer
        .submit(Priority::Background, move |con| {
            con.execute(
                "UPDATE batches SET finished_at=?, stats=? WHERE id=?",
                params![now(), skrynia_store::dumps(&Value::Object(stored)), batch],
            )?;
            journal::log(
                con,
                "import-end",
                "batch",
                &Value::from(batch),
                Some(&logged),
                Some(batch),
                Some(1),
            )
        })
        .wait()?;
    Ok(stats)
}

enum Outcome {
    Unchanged,
    New(u64),
    Copy,
    Asked(Question),
}

#[allow(clippy::too_many_arguments)]
fn import_one(
    writer: &Writer,
    reader: &Connection,
    root: &Path,
    root_name: &str,
    p: &Path,
    batch: i64,
    into: Option<&str>,
    whole_folder: bool,
    ask: bool,
    entries: &mut Vec<(String, f64)>,
) -> Result<Outcome> {
    let meta = fs::metadata(p)?;
    let path_text = p.to_str().ok_or_else(|| {
        Error::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "the file name is not valid text",
        ))
    })?;
    let inner = posix(p.strip_prefix(root).unwrap_or(p));
    let rel = format!("{root_name}/{inner}");
    let mtime = pytime::mtime(&meta).unwrap_or(0.0);
    entries.push((rel.clone(), mtime));
    // the same path, size and time as already imported: the file is not read again
    let known = reader
        .query_row(
            "SELECT 1 FROM origins o JOIN files f ON f.id=o.file_id
             WHERE o.path=? AND o.mtime=? AND f.size=? AND json_extract(f.extra,'$.gone') IS NULL",
            params![path_text, pytime::iso_ts(mtime), meta.len() as i64],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if known {
        return Ok(Outcome::Unchanged);
    }
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // with a place for new files: a picked file goes there by its name, a picked folder with its own
    // name and everything under it as it was
    let place = into.map(|into| {
        let kept = if whole_folder { rel.as_str() } else { name.as_str() };
        if into.is_empty() {
            kept.to_string()
        } else {
            format!("{into}/{kept}")
        }
    });
    let origin = Origin {
        name: &name,
        origin_path: path_text,
        rel: &rel,
        mtime: Some(mtime),
        ctime: pytime::ctime(&meta),
        batch_id: batch,
        parent_file_id: None,
        volume_id: None,
        place: place.as_deref(),
    };
    if !ask {
        let (_fid, new) = store(writer, reader, Source::Path(p), &origin)?;
        return Ok(if new {
            Outcome::New(meta.len())
        } else {
            Outcome::Copy
        });
    }
    let place = place.clone().unwrap_or_default();
    let (vid, vroot) = volume_path(reader, None)?;
    let question = |kind, new_id: String, size, existing: String, existing_place: String| Question {
        kind,
        source: path_text.to_string(),
        name: name.clone(),
        rel: rel.clone(),
        mtime: Some(mtime),
        ctime: pytime::ctime(&meta),
        batch,
        place: place.clone(),
        new_id,
        size,
        existing,
        existing_place,
    };
    // the name is taken in that folder: the same file, or another one with its name
    if let Some(there) = crate::places::taken(reader, vid, &vroot, &place)? {
        let new_id = sha256_file(p)?;
        let existing = match &there {
            crate::places::Taken::Stray(disk) => sha256_file(disk).unwrap_or_default(),
            t => t.file_id().unwrap_or_default().to_string(),
        };
        let kind = if existing == new_id { "same" } else { "name" };
        let existing = match there {
            crate::places::Taken::Stray(_) => String::new(),
            _ => existing,
        };
        return Ok(Outcome::Asked(question(kind, new_id, meta.len(), existing, place.clone())));
    }
    let tmp = vroot
        .join(".incoming")
        .join(format!("{}.part", uuid::Uuid::new_v4().simple()));
    let stored = store_with_tmp(writer, reader, Source::Path(p), &origin, vid, &vroot, &tmp, true);
    if stored.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    let (fid, new) = match stored? {
        Stored::Done(fid, new) => (fid, new),
        Stored::Known(fid, size) => {
            let (lies, trashed): (Option<String>, bool) = reader
                .query_row(
                    "SELECT (SELECT replace(rel_path,'\\','/') FROM locations WHERE file_id=f.id LIMIT 1),
                            f.trashed_at IS NOT NULL FROM files f WHERE f.id=?",
                    [&fid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
            let kind = if trashed { "bin" } else { "elsewhere" };
            return Ok(Outcome::Asked(question(kind, fid.clone(), size, fid, lies.unwrap_or_default())));
        }
    };
    let _ = fid;
    Ok(if new {
        Outcome::New(meta.len())
    } else {
        Outcome::Copy
    })
}

/// What [`check`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckReport {
    pub in_db: usize,
    /// In the database, not on the volume.
    pub missing: Vec<String>,
    /// On the volume with another size (or, with `full`, other content).
    pub bad: Vec<String>,
    /// On the volume, not in the database.
    pub orphans: Vec<String>,
}

/// `check`: compare the database with the disk. Only reads.
pub fn check(con: &Connection, full: bool, mut progress: impl FnMut(usize)) -> Result<CheckReport> {
    let mut out = CheckReport::default();
    let mut known: HashSet<Vec<String>> = HashSet::new();
    let mut stmt = con.prepare(
        "SELECT f.id, f.size, v.path, l.rel_path FROM files f
         JOIN locations l ON l.file_id=f.id JOIN volumes v ON v.id=l.volume_id
         WHERE json_extract(f.extra,'$.gone') IS NULL",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (id, size, vpath, rel) = row?;
        out.in_db += 1;
        let p = PathBuf::from(vpath).join(rel);
        known.insert(path_key(&p));
        match fs::metadata(&p) {
            Err(_) => out.missing.push(p.to_string_lossy().into_owned()),
            Ok(meta) => {
                if meta.len() as i64 != size
                    || (full && sha256_file(&p).ok().as_deref() != Some(&id))
                {
                    out.bad.push(p.to_string_lossy().into_owned());
                }
            }
        }
        if full && out.in_db % 200 == 0 {
            progress(out.in_db);
        }
    }
    // copies and links the user made are known too
    {
        let mut st = con.prepare("SELECT id, path FROM volumes")?;
        let vols = st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (vid, vpath) in vols {
            for p in crate::places::of_volume(con, vid)? {
                known.insert(path_key(&PathBuf::from(&vpath).join(&p.rel_path)));
            }
        }
    }
    let volumes: Vec<String> = con
        .prepare("SELECT path FROM volumes")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for vpath in volumes {
        let mut stack = vec![PathBuf::from(vpath)];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut subdirs = Vec::new();
            for entry in entries.flatten() {
                let p = entry.path();
                if fs::metadata(&p).map(|m| m.is_dir()).unwrap_or(false) {
                    let is_link = fs::symlink_metadata(&p)
                        .map(|m| m.file_type().is_symlink())
                        .unwrap_or(false);
                    if entry.file_name() != ".incoming" && !is_link {
                        subdirs.push(p);
                    }
                } else if !known.contains(&path_key(&p)) {
                    out.orphans.push(p.to_string_lossy().into_owned());
                }
            }
            stack.extend(subdirs.into_iter().rev());
        }
    }
    Ok(out)
}

/// The file ids per origin path: used by tests and by the interface to show where a file came from.
pub fn origins_of(con: &Connection, file_id: &str) -> Result<Vec<String>> {
    let mut stmt = con.prepare("SELECT rel FROM origins WHERE file_id=? ORDER BY id")?;
    let rows = stmt.query_map([file_id], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A place where the user put a file that the archive keeps only once: the same bytes were added from
/// two folders, so the second one was recorded as a copy, not written again. `kept` is where the one
/// stored file lies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyPlace {
    /// The place in the volume the copy would have had (`Фото/Шрайк/shrike_0.jpg`).
    pub place: String,
    pub file_id: String,
    pub kept: String,
}

fn join_place(prefix: &str, rel: &str) -> String {
    if prefix.is_empty() {
        rel.to_string()
    } else {
        format!("{prefix}/{rel}")
    }
}

/// [`CopyPlace`]s of a volume. Only reads. A batch's folder is learned from the files it placed under their
/// own names (`place = folder + origin.rel`); batches in the date layout have none and give no places. A
/// copy is shown only when another origin of the same file is exactly where the file lies, so a file the
/// user moved later shows no ghost at its old place.
pub fn copy_places(con: &Connection, volume_id: i64) -> Result<Vec<CopyPlace>> {
    use std::collections::HashMap;
    let mut st = con.prepare(
        "SELECT o.file_id, coalesce(o.batch_id, 0), o.rel, replace(l.rel_path, '\\', '/'), o.path,
                (SELECT COUNT(*) FROM origins x WHERE x.file_id=o.file_id AND x.parent_file_id IS NULL)
         FROM origins o JOIN files f ON f.id=o.file_id
         JOIN locations l ON l.file_id=o.file_id AND l.volume_id=?1
         WHERE f.trashed_at IS NULL AND o.parent_file_id IS NULL",
    )?;
    let rows: Vec<(String, i64, String, String, String, i64)> = st
        .query_map([volume_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    // each batch's folder: the prefix most of its placed files have
    let mut votes: HashMap<i64, HashMap<String, usize>> = HashMap::new();
    for (_, batch, rel, at, _, _) in &rows {
        let prefix = if at == rel {
            Some(String::new())
        } else {
            at.strip_suffix(rel.as_str())
                .and_then(|p| p.strip_suffix('/'))
                .map(str::to_string)
        };
        if let Some(p) = prefix {
            *votes.entry(*batch).or_default().entry(p).or_default() += 1;
        }
    }
    // a batch of nothing but copies has no placed file to vote: its folder as the import recorded it,
    // else (archives from before that was recorded) the folder most batches used
    let mut all: HashMap<String, usize> = HashMap::new();
    for v in votes.values() {
        for (p, n) in v {
            *all.entry(p.clone()).or_default() += n;
        }
    }
    let usual = all.into_iter().max_by_key(|(_, n)| *n).map(|(p, _)| p);
    let mut folder: HashMap<i64, String> = votes
        .into_iter()
        .filter_map(|(b, v)| v.into_iter().max_by_key(|(_, n)| *n).map(|(p, _)| (b, p)))
        .collect();
    let mut loose: HashMap<i64, HashSet<String>> = HashMap::new();
    let mut asked: HashSet<i64> = HashSet::new();
    {
        let mut st = con.prepare("SELECT id, stats FROM batches WHERE kind='import'")?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, stats) in rows {
            let stats = stats.and_then(|s| serde_json::from_str::<Value>(&s).ok());
            if stats.as_ref().and_then(|v| v.get("asked")).and_then(Value::as_bool) == Some(true) {
                asked.insert(id);
            }
            if let Some(list) = stats.as_ref().and_then(|v| v.get("loose")).and_then(Value::as_array) {
                loose.insert(id, list.iter().filter_map(Value::as_str).map(str::to_string).collect());
            }
            let into = stats.and_then(|v| v.get("into").and_then(Value::as_str).map(str::to_string));
            match into {
                Some(f) => {
                    folder.insert(id, f);
                }
                None => {
                    if let Some(u) = &usual {
                        folder.entry(id).or_insert_with(|| u.clone());
                    }
                }
            }
        }
    }
    let taken: HashSet<String> = {
        let mut st = con.prepare("SELECT lower(replace(rel_path, '\\', '/')) FROM locations WHERE volume_id=?")?;
        let v = st
            .query_map([volume_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
        v
    };
    let mut by_file: HashMap<&str, Vec<(Option<String>, &str, bool)>> = HashMap::new();
    for (fid, batch, rel, at, path, n) in &rows {
        if *n > 1 {
            let by_name = loose.get(batch).is_some_and(|l| l.contains(path));
            let rel = if by_name { rel.rsplit('/').next().unwrap_or(rel) } else { rel.as_str() };
            let expected = folder.get(batch).map(|p| join_place(p, rel));
            by_file
                .entry(fid.as_str())
                .or_default()
                .push((expected, at.as_str(), asked.contains(batch)));
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (fid, list) in by_file {
        let at = list[0].1;
        if !list.iter().any(|(e, _, _)| e.as_deref() == Some(at)) {
            continue; // the file was moved (or renamed) since: nothing to say about the old places
        }
        for (expected, _, was_asked) in &list {
            // the user answered for that file himself (a copy, a link, or not to add it)
            if *was_asked {
                continue;
            }
            let Some(place) = expected else { continue };
            if place == at || taken.contains(&place.to_lowercase()) || !seen.insert(place.to_lowercase()) {
                continue;
            }
            out.push(CopyPlace {
                place: place.clone(),
                file_id: fid.to_string(),
                kept: at.to_string(),
            });
        }
    }
    out.sort_by(|a, b| a.place.cmp(&b.place));
    Ok(out)
}
