//! Moving the files of the old layout (`2025/03/2025-03-04_120000_ab12.jpg`, a folder of the year and
//! month and a name of the date) into the archive's top under their own names: one press of
//! «Перекласти» in the window ([`run`]); [`state`] counts what is there, [`plan_to_root`] shows the names.
//!
//! Only files in year/month folders of the originals' folder move; folders the user made, the archive's
//! own folders (`.incoming` in it, and the data folder's `.skrynia`, `кеш` and the rest, which lie outside
//! the originals) are not touched. Files in the bin move with the rest, since they are still kept.
//!
//! Nothing is ever written over, and a run cut off anywhere (the window closed, the power gone) is
//! finished by the next one:
//! - the whole plan (every file with the name it gets) is written to the archive before the first file
//!   moves, so a run cut off goes on with the same names;
//! - files move a few hundred at a time; each group's paths change in the database in one transaction
//!   right after its files moved;
//! - every file is looked at where it is now: still at the old place (moved now), already at the new
//!   place with the same content (only the database follows), or gone (left as it is);
//! - a file another program holds is tried a few times, then left for the next run; the rest go on.
//!
//! Own names come first: every file whose own name is free gets it; only then do the others get
//! ` (2)`, ` (3)`…, never a number that is someone's own name. Windows' own small files (`Thumbs.db`,
//! `desktop.ini`, `.DS_Store`) do not keep an emptied year/month folder; a folder with anything else in
//! it stays, and the answer says so.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_store::{journal, Archive, Priority, Result, Writer};

use crate::import::{sha256_file, volume_path};

/// The plan of a run under way, kept in `meta` until the run is over.
const PLAN_KEY: &str = "to_root_plan";
/// How many entries of the plan are done (the next group starts there).
const AT_KEY: &str = "to_root_at";
/// The user pressed «Перекласти»: files left over (held by another program) are moved on the next
/// opening without asking again. Cleared when nothing is left.
const WANTED_KEY: &str = "to_root_wanted";

/// Files moved before their paths change in the database.
pub const GROUP: usize = 300;
/// The pauses before trying again a file another program holds.
const TRIES: [u64; 3] = [150, 400, 900];

/// Small files the system leaves in folders of pictures; they never keep a folder.
const JUNK: [&str; 4] = ["thumbs.db", "desktop.ini", ".ds_store", "ehthumbs.db"];

/// One file to move: its id, where it lies now and where it goes (paths inside the originals' folder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub file_id: String,
    pub from: String,
    pub to: String,
    /// The file's own name was taken, so it gets ` (2)` or the like.
    pub renamed: bool,
}

/// What [`run`] would do.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub volume_id: i64,
    pub root: PathBuf,
    pub moves: Vec<Move>,
}

impl Plan {
    /// How many files move, from which folders, and which get another name.
    pub fn to_json(&self) -> Value {
        let mut folders: BTreeMap<String, usize> = BTreeMap::new();
        for m in &self.moves {
            let folder = m.from.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
            *folders.entry(folder.to_string()).or_default() += 1;
        }
        json!({
            "files": self.moves.len(),
            "folders": folders.into_iter().map(|(f, n)| json!({"folder": f, "files": n})).collect::<Vec<_>>(),
            "renamed": self.moves.iter().filter(|m| m.renamed).map(|m| json!({"from": m.from, "to": m.to})).collect::<Vec<_>>(),
            "sample": self.moves.iter().take(20).map(|m| json!({"from": m.from, "to": m.to})).collect::<Vec<_>>(),
        })
    }

    fn save(&self) -> String {
        json!({
            "volume_id": self.volume_id,
            "moves": self.moves.iter().map(|m| json!([m.file_id, m.from, m.to, m.renamed])).collect::<Vec<_>>(),
        })
        .to_string()
    }

    fn load(text: &str, root: PathBuf) -> Option<Plan> {
        let v: Value = serde_json::from_str(text).ok()?;
        let moves = v["moves"]
            .as_array()?
            .iter()
            .filter_map(|m| {
                Some(Move {
                    file_id: m[0].as_str()?.to_string(),
                    from: m[1].as_str()?.to_string(),
                    to: m[2].as_str()?.to_string(),
                    renamed: m[3].as_bool().unwrap_or(false),
                })
            })
            .collect();
        Some(Plan {
            volume_id: v["volume_id"].as_i64()?,
            root,
            moves,
        })
    }
}

/// A path of the old layout: `YYYY/MM/name` (with `/` or `\`).
fn dated(rel: &str) -> bool {
    let rel = rel.replace('\\', "/");
    let parts: Vec<&str> = rel.split('/').collect();
    parts.len() == 3 && year(parts[0]) && month(parts[1]) && !parts[2].is_empty()
}

fn year(s: &str) -> bool {
    s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit())
}

fn month(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit())
}

/// The file's own name: from where it was first found; the name on disk when that is not known.
fn own_name(origin: Option<&str>, disk: &str) -> String {
    let name = origin
        .and_then(|p| p.rsplit(['/', '\\']).next())
        .map(str::trim)
        .filter(|n| {
            !n.is_empty()
                && *n != "."
                && *n != ".."
                && !n.contains([':', '*', '?', '"', '<', '>', '|'])
        })
        .unwrap_or(disk);
    name.to_string()
}

/// `name (n).ext`
fn numbered(name: &str, n: usize) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{} ({n}){}", &name[..i], &name[i..]),
        _ => format!("{name} ({n})"),
    }
}

fn meta_get(con: &Connection, key: &str) -> Result<Option<String>> {
    Ok(con
        .query_row("SELECT value FROM meta WHERE key=?", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()?)
}

fn meta_set(con: &Connection, key: &str, value: &str) -> Result<()> {
    con.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES(?, ?)",
        params![key, value],
    )?;
    Ok(())
}

/// Every file of the year/month folders with the name it would get at the top. Changes nothing.
pub fn plan_to_root(con: &Connection) -> Result<Plan> {
    let (vid, root) = volume_path(con, None)?;
    // names at the top already: on disk (any file or folder) and in the database; Windows does not tell
    // big letters from small, so neither does this
    let mut taken: HashSet<String> = HashSet::new();
    if let Ok(dir) = fs::read_dir(&root) {
        for e in dir.flatten() {
            taken.insert(e.file_name().to_string_lossy().to_lowercase());
        }
    }
    let mut st = con.prepare(
        "SELECT l.file_id, l.rel_path,
                (SELECT o.path FROM origins o WHERE o.file_id=l.file_id ORDER BY o.id LIMIT 1)
         FROM locations l WHERE l.volume_id=? ORDER BY l.rel_path",
    )?;
    let rows = st
        .query_map([vid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?.replace('\\', "/"),
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (_, rel, _) in &rows {
        if !rel.contains('/') {
            taken.insert(rel.to_lowercase());
        }
    }
    let wanted: Vec<(String, String, String)> = rows
        .into_iter()
        .filter(|(_, rel, _)| dated(rel))
        .map(|(fid, rel, origin)| {
            let disk = rel.rsplit('/').next().unwrap_or(&rel).to_string();
            let name = own_name(origin.as_deref(), &disk);
            (fid, rel, name)
        })
        .collect();
    // own names first: every file whose own name is free gets it
    let own: HashSet<String> = wanted.iter().map(|(_, _, n)| n.to_lowercase()).collect();
    let mut given: Vec<Option<String>> = vec![None; wanted.len()];
    for (i, (_, _, name)) in wanted.iter().enumerate() {
        if taken.insert(name.to_lowercase()) {
            given[i] = Some(name.clone());
        }
    }
    // then the rest, with a number that is nobody's own name
    for (i, (_, _, name)) in wanted.iter().enumerate() {
        if given[i].is_some() {
            continue;
        }
        let mut n = 2;
        let mut to = numbered(name, n);
        while taken.contains(&to.to_lowercase()) || own.contains(&to.to_lowercase()) {
            n += 1;
            to = numbered(name, n);
        }
        taken.insert(to.to_lowercase());
        given[i] = Some(to);
    }
    let moves = wanted
        .into_iter()
        .zip(given)
        .map(|((file_id, from, name), to)| {
            let to = to.unwrap_or_default();
            Move {
                renamed: to != name,
                file_id,
                from,
                to,
            }
        })
        .collect();
    Ok(Plan {
        volume_id: vid,
        root,
        moves,
    })
}

/// How things stand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// Files in year/month folders that are there on disk (those that are gone cannot be moved).
    pub files: usize,
    /// Kept in year/month folders by the database, but not on disk.
    pub missing: usize,
    /// A run was cut off: the next opening finishes it.
    pub unfinished: bool,
    /// The user pressed «Перекласти» and files were left (another program held them): the next
    /// opening moves them without asking again.
    pub wanted: bool,
}

impl State {
    /// A run is to go on by itself when the archive opens.
    pub fn resume(&self) -> bool {
        self.unfinished || (self.wanted && self.files > 0)
    }
}

/// How many files the database keeps in year/month folders, read from any version of the archive (it
/// is asked before an archive of the previous schema is brought up).
pub fn dated_files(con: &Connection) -> Result<usize> {
    let (vid, _) = volume_path(con, None)?;
    let mut st = con.prepare("SELECT rel_path FROM locations WHERE volume_id=?")?;
    let n = st
        .query_map([vid], |r| r.get::<_, String>(0))?
        .filter_map(|r| r.ok())
        .filter(|p| dated(p))
        .count();
    Ok(n)
}

pub fn state(con: &Connection) -> Result<State> {
    let (vid, root) = volume_path(con, None)?;
    let mut st = con.prepare("SELECT rel_path FROM locations WHERE volume_id=?")?;
    let dated_paths: Vec<String> = st
        .query_map([vid], |r| r.get::<_, String>(0))?
        .filter_map(|r| r.ok())
        .filter(|p| dated(p))
        .collect();
    let files = dated_paths
        .iter()
        .filter(|p| root.join(p.replace('\\', "/")).is_file())
        .count();
    Ok(State {
        files,
        missing: dated_paths.len() - files,
        unfinished: meta_get(con, PLAN_KEY)?.is_some(),
        wanted: meta_get(con, WANTED_KEY)?.as_deref() == Some("1"),
    })
}

/// What [`run`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub moved: usize,
    /// Still in their year/month folders, since another program held them (or their new name turned
    /// up meanwhile): moved on the next run.
    pub left: usize,
    /// Kept in year/month folders by the database but not on disk: left as they were.
    pub missing: usize,
    /// Year/month folders removed because nothing of the user's was left in them.
    pub folders_removed: usize,
    /// Year/month folders that stay, since something else is in them, as «2025 › 03».
    pub folders_kept: Vec<String>,
}

impl Applied {
    pub fn to_json(&self) -> Value {
        json!({
            "moved": self.moved,
            "left": self.left,
            "missing": self.missing,
            "folders_removed": self.folders_removed,
            "folders_kept": self.folders_kept,
        })
    }
}

/// How one file went.
enum Step {
    /// Moved now: the database is to follow.
    Moved,
    /// Already at the top under this name with the same content (an earlier run moved it and was cut
    /// off before the database followed): only the database follows.
    There(String),
    /// The database already keeps the new path.
    Done,
    /// Held by another program, or the new name was taken meanwhile: tried again next run.
    Left,
    /// Neither at the old place nor at the top.
    Missing,
}

/// Finds a file that is already at the archive's top though the database still keeps it in a
/// year/month folder (a run of the earlier version moved the files first and was cut off): by its size
/// among the top's files the database does not know, then by its content.
struct Finder {
    root: PathBuf,
    /// Names (small letters) of files at the top that the database keeps, or that were taken back.
    known: HashSet<String>,
    by_size: Option<std::collections::HashMap<u64, Vec<String>>>,
}

impl Finder {
    fn new(con: &Connection, vid: i64, root: &Path) -> Result<Finder> {
        let mut st = con.prepare(
            "SELECT replace(rel_path, '\\', '/') FROM locations WHERE volume_id=?",
        )?;
        let known = st
            .query_map([vid], |r| r.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .filter(|p| !p.contains('/'))
            .map(|p| p.to_lowercase())
            .collect();
        Ok(Finder {
            root: root.to_path_buf(),
            known,
            by_size: None,
        })
    }

    fn find(&mut self, con: &Connection, file_id: &str) -> Result<Option<String>> {
        let size: Option<i64> = con
            .query_row("SELECT size FROM files WHERE id=?", [file_id], |r| r.get(0))
            .optional()?;
        let Some(size) = size else {
            return Ok(None);
        };
        let root = self.root.clone();
        let by_size = self.by_size.get_or_insert_with(|| {
            let mut map: std::collections::HashMap<u64, Vec<String>> = Default::default();
            for e in fs::read_dir(&root).into_iter().flatten().flatten() {
                if let Ok(m) = e.metadata() {
                    if m.is_file() {
                        map.entry(m.len())
                            .or_default()
                            .push(e.file_name().to_string_lossy().to_string());
                    }
                }
            }
            map
        });
        for name in by_size.get(&(size as u64)).into_iter().flatten() {
            if self.known.contains(&name.to_lowercase()) {
                continue;
            }
            if sha256_file(&self.root.join(name)).ok().as_deref() == Some(file_id) {
                self.known.insert(name.to_lowercase());
                return Ok(Some(name.clone()));
            }
        }
        Ok(None)
    }
}

/// Rename, trying again a few times when another program holds the file. Never writes over: a name that
/// exists stops it.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    let mut last = None;
    for pause in TRIES.iter().copied().chain([0]) {
        if fs::symlink_metadata(to).is_ok() {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "taken"));
        }
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(e),
            Err(e) => {
                last = Some(e);
                if pause > 0 {
                    std::thread::sleep(Duration::from_millis(pause));
                }
            }
        }
    }
    Err(last.unwrap_or_else(|| io::Error::other("not moved")))
}

fn step(con: &Connection, plan: &Plan, m: &Move, finder: &mut Finder) -> Result<Step> {
    let paths: Vec<String> = {
        let mut st = con.prepare_cached(
            "SELECT replace(rel_path, '\\', '/') FROM locations WHERE file_id=? AND volume_id=?",
        )?;
        let rows = st.query_map(params![m.file_id, plan.volume_id], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if !paths.iter().any(|p| p == &m.from) {
        return Ok(if paths.iter().any(|p| p == &m.to) {
            Step::Done
        } else {
            Step::Missing
        });
    }
    let from = plan.root.join(&m.from);
    let to = plan.root.join(&m.to);
    if from.is_file() {
        return Ok(match move_file(&from, &to) {
            Ok(()) => {
                finder.known.insert(m.to.to_lowercase());
                Step::Moved
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Step::Missing,
            Err(_) => Step::Left,
        });
    }
    // not at the old place: an earlier run moved it and was cut off before the database followed
    if to.is_file()
        && !finder.known.contains(&m.to.to_lowercase())
        && sha256_file(&to).ok().as_deref() == Some(m.file_id.as_str())
    {
        finder.known.insert(m.to.to_lowercase());
        return Ok(Step::There(m.to.clone()));
    }
    Ok(match finder.find(con, &m.file_id)? {
        Some(name) => Step::There(name),
        None => Step::Missing,
    })
}

/// Move every file of the year/month folders to the archive's top. A run cut off before goes on first
/// with its own plan; then whatever is still in year/month folders gets a new one. `progress` gets
/// (files done, files in the plan).
pub fn run(writer: &Writer, mut progress: impl FnMut(usize, usize)) -> Result<Applied> {
    let path = writer.path().to_path_buf();
    let reader = || Archive::reader(&path);
    writer
        .submit(Priority::User, |con| meta_set(con, WANTED_KEY, "1"))
        .wait()?;
    let mut moved = 0;
    let mut months: BTreeSet<String> = BTreeSet::new();
    for _ in 0..2 {
        let con = reader()?;
        let (_, root) = volume_path(&con, None)?;
        let saved = meta_get(&con, PLAN_KEY)?.and_then(|t| Plan::load(&t, root));
        let resumed = saved.is_some();
        let (plan, at) = match saved {
            Some(p) => {
                let at = meta_get(&con, AT_KEY)?
                    .and_then(|a| a.parse::<usize>().ok())
                    .unwrap_or(0)
                    .min(p.moves.len());
                (p, at)
            }
            None => {
                let p = plan_to_root(&con)?;
                if p.moves.is_empty() {
                    break;
                }
                let text = p.save();
                writer
                    .submit(Priority::User, move |con| {
                        meta_set(con, PLAN_KEY, &text)?;
                        meta_set(con, AT_KEY, "0")
                    })
                    .wait()?;
                (p, 0)
            }
        };
        moved += one_plan(writer, &con, &plan, at, &mut progress)?;
        months.extend(
            plan.moves
                .iter()
                .filter_map(|m| m.from.rsplit_once('/').map(|(d, _)| d.to_string())),
        );
        writer
            .submit(Priority::User, |con| {
                con.execute(
                    "DELETE FROM meta WHERE key IN (?, ?)",
                    params![PLAN_KEY, AT_KEY],
                )?;
                Ok(())
            })
            .wait()?;
        // a run that finished a cut-off plan goes on with the files still in old folders
        if !resumed {
            break;
        }
    }
    let con = reader()?;
    let now = state(&con)?;
    // the months that still hold files of the archive (held by another program) are not «the user's»
    let ours: HashSet<String> = {
        let mut st = con.prepare("SELECT replace(rel_path, '\\', '/') FROM locations")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.filter_map(|r| r.ok())
            .filter(|p| dated(p))
            .filter_map(|p| p.rsplit_once('/').map(|(d, _)| d.to_string()))
            .collect()
    };
    let (removed, kept) = tidy(&volume_path(&con, None)?.1, &months, &ours);
    if now.files == 0 {
        writer
            .submit(Priority::User, |con| {
                con.execute("DELETE FROM meta WHERE key=?", [WANTED_KEY])?;
                Ok(())
            })
            .wait()?;
    }
    Ok(Applied {
        moved,
        left: now.files,
        missing: now.missing,
        folders_removed: removed,
        folders_kept: kept,
    })
}

/// One plan from entry `at` on, a group at a time; answers how many files are at their new place now.
fn one_plan(
    writer: &Writer,
    con: &Connection,
    plan: &Plan,
    at: usize,
    progress: &mut impl FnMut(usize, usize),
) -> Result<usize> {
    let mut moved = 0;
    let all = plan.moves.len();
    let mut finder = Finder::new(con, plan.volume_id, &plan.root)?;
    let mut i = at;
    progress(i, all);
    while i < all {
        let end = (i + GROUP).min(all);
        let mut follow: Vec<Move> = Vec::new();
        for (k, m) in plan.moves[i..end].iter().enumerate() {
            if k > 0 {
                progress(i + k, all);
            }
            match step(con, plan, m, &mut finder)? {
                Step::Moved => follow.push(m.clone()),
                Step::There(name) => follow.push(Move {
                    to: name,
                    ..m.clone()
                }),
                Step::Done => moved += 1,
                Step::Left | Step::Missing => {}
            }
        }
        let vid = plan.volume_id;
        let group = follow.clone();
        let unmatched = writer
            .submit(Priority::User, move |con| {
                let mut unmatched = Vec::new();
                for m in &group {
                    let n = con.execute(
                        "UPDATE locations SET rel_path=?1
                         WHERE file_id=?2 AND volume_id=?3 AND replace(rel_path, '\\', '/')=?4",
                        params![m.to, m.file_id, vid, m.from],
                    )?;
                    if n == 0 {
                        unmatched.push(m.clone());
                        continue;
                    }
                    let mut data = Map::new();
                    data.insert("from".into(), m.from.clone().into());
                    data.insert("to".into(), m.to.clone().into());
                    journal::log(
                        con,
                        "move",
                        "file",
                        &Value::from(m.file_id.clone()),
                        Some(&data),
                        None,
                        Some(1),
                    )?;
                }
                meta_set(con, AT_KEY, &end.to_string())?;
                Ok(unmatched)
            })
            .wait()?;
        // the database stopped keeping the file there while it moved: it goes back
        for m in &unmatched {
            let _ = fs::rename(plan.root.join(&m.to), plan.root.join(&m.from));
        }
        moved += follow.len() - unmatched.len();
        i = end;
        progress(i, all);
    }
    Ok(moved)
}

/// Remove the year/month folders of `months` (`2025/03`) that hold nothing of the user's (the system's
/// small files go first), then their years when empty. Answers how many went and which months stay.
fn tidy(root: &Path, months: &BTreeSet<String>, ours: &HashSet<String>) -> (usize, Vec<String>) {
    let junk = |p: &Path| {
        p.is_file()
            && p.file_name()
                .map(|n| JUNK.contains(&n.to_string_lossy().to_lowercase().as_str()))
                .unwrap_or(false)
    };
    // empty but for the system's small files: those go, then the folder
    let clear = |dir: &Path| -> bool {
        let Ok(list) = fs::read_dir(dir) else {
            return false;
        };
        let entries: Vec<PathBuf> = list.flatten().map(|e| e.path()).collect();
        if !entries.iter().all(|p| junk(p)) {
            return false;
        }
        for p in &entries {
            let _ = fs::remove_file(p);
        }
        fs::remove_dir(dir).is_ok()
    };
    let mut removed = 0;
    let mut kept = Vec::new();
    let mut years: BTreeSet<String> = BTreeSet::new();
    for m in months {
        let Some((y, mo)) = m.split_once('/') else {
            continue;
        };
        if !(year(y) && month(mo)) {
            continue;
        }
        years.insert(y.to_string());
        let dir = root.join(y).join(mo);
        if !dir.exists() {
            continue;
        }
        if clear(&dir) {
            removed += 1;
        } else if !ours.contains(m) {
            kept.push(format!("{y} › {mo}"));
        }
    }
    for y in years {
        let dir = root.join(&y);
        if dir.exists() && clear(&dir) {
            removed += 1;
        }
    }
    (removed, kept)
}

/// An archive moved or copied to another folder or disk still names its old originals' folder. When
/// that folder is gone and the `Оригінали` folder in the data folder holds these files (the first few
/// are looked at, the smallest of them by its content), the archive is pointed there. Answers whether
/// it was.
pub fn fix_moved_originals(writer: &Writer, data: &Path) -> Result<bool> {
    let con = Archive::reader(writer.path())?;
    let Ok((vid, recorded)) = volume_path(&con, None) else {
        return Ok(false);
    };
    let here = data.join("Оригінали");
    if recorded.exists() || !here.is_dir() || recorded == here {
        return Ok(false);
    }
    let mut st = con.prepare(
        "SELECT l.file_id, replace(l.rel_path, '\\', '/'), f.size FROM locations l
         JOIN files f ON f.id=l.file_id WHERE l.volume_id=? ORDER BY l.rowid LIMIT 8",
    )?;
    let sample = st
        .query_map([vid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let Some((id, rel, _)) = sample.iter().min_by_key(|s| s.2) else {
        return Ok(false);
    };
    let all_there = sample.iter().all(|(_, rel, size)| {
        fs::metadata(here.join(rel)).is_ok_and(|m| m.len() as i64 == *size)
    });
    if !all_there || sha256_file(&here.join(rel)).ok().as_deref() != Some(id.as_str()) {
        return Ok(false);
    }
    let path = here.to_string_lossy().to_string();
    writer
        .submit(Priority::User, move |con| {
            con.execute("UPDATE volumes SET path=? WHERE id=?", params![path, vid])?;
            Ok(())
        })
        .wait()?;
    Ok(true)
}
