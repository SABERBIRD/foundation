//! Changes made in the folder outside Скриня (docs/journal.md, section 4): renamed, moved, changed, new and
//! missing files. The folder is the truth; a look only reads it, and never changes, moves or brings back a
//! file.
//!
//! The walk reads names, sizes and times; only a file that is new or looks changed is read. All of it goes
//! on beside the window; what was found is checked once more inside the short write that records it, so a
//! file that Скриня itself moved meanwhile is not mistaken for one moved by hand.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_import::import::{is_project_dir, sha256_file, REGEN_ANYWHERE, REGEN_DIRS, SKIP_NAMES};
use skrynia_import::places::{read_link, LINK_EXT};
use skrynia_store::{dumps, hints, journal, now, queue, Archive, Priority, Result, Writer};

use crate::items::{self, Item};
use crate::line::Seen as Read;
use crate::pen::Pen;
use crate::restore::adopt;
use crate::{capture, Changes};

/// The folders of the space with files that are not in the archive.
pub const LOOSE: [&str; 3] = ["Нотатки", "Диктування", "Розповіді"];
/// How often the folder is looked at while the space is open.
const EVERY: Duration = Duration::from_secs(300);
/// The shortest time between two looks asked for by coming back to the window.
const REST: Duration = Duration::from_secs(10);
/// A file changed so recently can still be written to: the next look takes it.
const FRESH: Duration = Duration::from_secs(3);
/// A file is missing when it is not there twice, this far apart.
const TWICE: Duration = Duration::from_secs(2);

/// When the folder was looked at.
#[derive(Debug, Default)]
pub struct Seen {
    last: Option<Instant>,
    /// How long it took: a large folder on a slow disk is looked at less often.
    took: Duration,
    asked: bool,
    again: Option<Instant>,
}

impl Seen {
    pub(crate) fn soon(&mut self) {
        self.asked = true;
    }

    fn due(&self) -> bool {
        let since = self.last.map(|l| l.elapsed());
        since.is_none_or(|s| s >= EVERY.max(self.took * 50) || (self.asked && s >= REST.max(self.took * 10)))
            || self.again.is_some_and(|a| Instant::now() >= a)
    }
}

/// What a look found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub moved: usize,
    pub changed: usize,
    pub new: usize,
    pub missing: usize,
    pub back: usize,
}

impl Found {
    pub fn any(&self) -> bool {
        *self != Found::default()
    }
}

/// One file on the disk.
#[derive(Debug, Clone)]
struct Disk {
    size: i64,
    at: i64,
}

struct Walk {
    files: BTreeMap<String, Disk>,
    /// Folders that could not be read: nothing under them is called missing.
    closed: Vec<String>,
}

fn walk(root: &Path, head: &str, out: &mut Walk) {
    let mut stack = vec![(root.to_path_buf(), head.to_owned(), false)];
    while let Some((dir, head, project)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            out.closed.push(format!("{head}/"));
            continue;
        };
        let (mut dirs, mut files) = (Vec::new(), Vec::new());
        for e in entries {
            let Ok(e) = e else {
                out.closed.push(format!("{head}/"));
                break;
            };
            let name = e.file_name().to_string_lossy().into_owned();
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(name),
                Ok(t) if t.is_file() => files.push(name),
                _ => {}
            }
        }
        // what a build makes again is no file of his, as when a project is added
        let project = project || is_project_dir(&dirs, &files);
        for d in dirs {
            let low = d.to_lowercase();
            if d.starts_with('.')
                || d == "$RECYCLE.BIN"
                || REGEN_ANYWHERE.contains(&low.as_str())
                || (project && REGEN_DIRS.contains(&low.as_str()))
            {
                continue;
            }
            stack.push((dir.join(&d), format!("{head}/{d}"), project));
        }
        for f in files {
            let low = f.to_lowercase();
            if f.starts_with('.')
                || f.starts_with("~$")
                || SKIP_NAMES.contains(&low.as_str())
                || [".part", ".tmp", ".crdownload"].iter().any(|e| low.ends_with(e))
            {
                continue;
            }
            let path = format!("{head}/{f}");
            match crate::notes::stamp(&dir.join(&f)) {
                Some((size, at)) => {
                    out.files.insert(path, Disk { size, at });
                }
                None => out.closed.push(path),
            }
        }
    }
}

/// Something to record, found outside a write.
#[derive(Debug, Clone)]
enum Find {
    /// The place `id` is at another path now.
    Moved { id: String, to: String, disk: Disk },
    /// Other content at the same path.
    Changed { id: String, path: String, file: String, disk: Disk },
    /// A file nobody brought through Скриня.
    New { path: String, file: String, disk: Disk },
    Missing { id: String },
    /// The journal of another device says where it is, and it is there.
    AsSaid { id: String, disk: Disk },
    /// Seen again as it was: only the note of its time.
    Same { path: String, file: String, disk: Disk },
}

fn fresh(d: &Disk) -> bool {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros() as i64;
    (0..FRESH.as_micros() as i64).contains(&(now - d.at))
}

/// The content of a file on the disk, when it stayed the same while it was read.
fn content(path: &Path, d: &Disk) -> Option<String> {
    let id = sha256_file(path).ok()?;
    let after = crate::notes::stamp(path)?;
    (after == (d.size, d.at)).then_some(id)
}

impl Changes {
    /// Ask for a look at the folder soon (he came back to the window: he may have been in the folder).
    pub fn look_soon(&self) {
        self.looked.lock().unwrap_or_else(|e| e.into_inner()).soon();
    }

    /// [`Changes::look`] when it is time for one.
    pub fn look_when_due(&self, writer: &Writer, go: &mut dyn FnMut() -> bool) -> Result<Option<Found>> {
        if !self.looked.lock().unwrap_or_else(|e| e.into_inner()).due() {
            return Ok(None);
        }
        self.look(writer, go).map(Some)
    }

    /// Look at the folder and record what was changed in it outside Скриня.
    pub fn look(&self, writer: &Writer, go: &mut dyn FnMut() -> bool) -> Result<Found> {
        {
            let mut s = self.looked.lock().unwrap_or_else(|e| e.into_inner());
            (s.asked, s.again) = (false, None);
        }
        let began = Instant::now();
        let mut found = Found::default();
        let mut later = false;
        let finds = self.finds(writer, go, &mut later)?;
        let space = self.space().to_path_buf();
        // the user's own files of the space are his change; everything else nobody made in Скриня
        let mine = |f: &Find| match f {
            Find::New { path, .. } | Find::Moved { to: path, .. } | Find::Changed { path, .. } => {
                hints::take_wrote(&space.join(path))
            }
            _ => false,
        };
        let (same, finds): (Vec<Find>, Vec<Find>) = finds.into_iter().partition(|f| matches!(f, Find::Same { .. }));
        let (his, others): (Vec<Find>, Vec<Find>) = finds.into_iter().partition(mine);
        for (finds, outside, quiet) in [(same, false, true), (his, false, false), (others, true, false)] {
            for some in finds.chunks(if quiet { 1000 } else { 50 }) {
                if !go() {
                    break;
                }
                let (some, space) = (some.to_vec(), space.clone());
                let job = move |con: &Connection| {
                    if outside {
                        capture::note(con, "outside", "")?;
                    }
                    let mut found = Found::default();
                    for f in &some {
                        record(con, &space, f, &mut found)?;
                    }
                    Ok(found)
                };
                let r = if quiet {
                    writer.submit_quietly(Priority::Background, job).wait()?
                } else {
                    writer.submit(Priority::Background, job).wait()?
                };
                found.moved += r.moved;
                found.changed += r.changed;
                found.new += r.new;
                found.missing += r.missing;
                found.back += r.back;
            }
        }
        let mut s = self.looked.lock().unwrap_or_else(|e| e.into_inner());
        s.last = Some(Instant::now());
        // the pause that makes sure a missing file is missing is no work
        s.took = began.elapsed().saturating_sub(TWICE);
        s.again = later.then(|| Instant::now() + FRESH);
        Ok(found)
    }

    fn finds(&self, writer: &Writer, go: &mut dyn FnMut() -> bool, later: &mut bool) -> Result<Vec<Find>> {
        let con = Archive::reader(writer.path())?;
        let Some(pen) = Pen::new(&con)? else { return Ok(Vec::new()) };
        if busy(&con)? {
            return Ok(Vec::new());
        }
        let space = self.space();
        let volumes = items::volumes(&con)?;
        let mut disk = Walk { files: BTreeMap::new(), closed: Vec::new() };
        for (_, root, head) in &volumes {
            if root.is_dir() {
                walk(root, head, &mut disk);
            } else {
                disk.closed.push(format!("{head}/"));
            }
        }
        for l in LOOSE {
            if space.join(l).is_dir() {
                walk(&space.join(l), l, &mut disk);
            }
        }
        if !go() {
            return Ok(Vec::new());
        }
        // what this device knows of its places
        let known: Vec<Item> = con
            .prepare("SELECT id,path,file,how,bin,lies,gone FROM log_items ORDER BY path")?
            .query_map([], |r| {
                Ok(Item {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    file: r.get(2)?,
                    how: r.get(3)?,
                    bin: r.get(4)?,
                    lies: r.get(5)?,
                    gone: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        // the folder of the originals is suddenly empty: a disk that is not connected, not a word of his
        for (_, _, head) in &volumes {
            let inside = format!("{head}/");
            let had = known.iter().any(|i| i.bin.is_none() && i.gone.is_none() && i.path.starts_with(&inside));
            if had && !disk.files.keys().any(|p| p.starts_with(&inside)) {
                disk.closed.push(inside);
            }
        }
        let sizes: HashMap<String, i64> = con
            .prepare("SELECT id,size FROM files")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut stamp = con.prepare("SELECT size,at,file FROM log_disk WHERE path=?")?;
        let mut last = |path: &str| -> Result<Option<(i64, i64, String)>> {
            Ok(stamp.query_row([path], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?)
        };
        let mut out = Vec::new();
        let mut missing: Vec<&Item> = Vec::new();
        for i in &known {
            if i.bin.is_some() || i.gone.is_some() {
                // in the bin here, and taken out of it elsewhere: the files came with the folder
                if i.bin.is_some() {
                    if let (Some(s), Some(d)) = (items::said(&pen.st, &i.id)?, disk.files.get(&i.path)) {
                        let lies = i.lies.as_ref().map(|l| items::on_disk(space, &volumes, l));
                        if s.bin.is_none() && s.gone.is_none() && lies.is_some_and(|l| !l.exists()) {
                            out.push(Find::AsSaid { id: i.id.clone(), disk: d.clone() });
                            disk.files.remove(&i.path);
                        }
                    }
                }
                continue;
            }
            match disk.files.remove(&i.path) {
                Some(d) => match last(&i.path)? {
                    Some((size, at, _)) if (size, at) == (d.size, d.at) => {}
                    // the first look trusts the size: hashing a whole archive takes hours
                    None if i.how == "link" || sizes.get(&i.file) == Some(&d.size) => {
                        out.push(Find::Same { path: i.path.clone(), file: i.file.clone(), disk: d });
                    }
                    _ if i.how == "link" => {
                        out.push(Find::Same { path: i.path.clone(), file: i.file.clone(), disk: d });
                    }
                    _ => {
                        if fresh(&d) {
                            *later = true;
                            continue;
                        }
                        if !go() {
                            return Ok(out);
                        }
                        match content(&items::on_disk(space, &volumes, &i.path), &d) {
                            Some(f) if f == i.file => out.push(Find::Same { path: i.path.clone(), file: f, disk: d }),
                            Some(f) => {
                                out.push(Find::Changed { id: i.id.clone(), path: i.path.clone(), file: f, disk: d })
                            }
                            None => *later = true,
                        }
                    }
                },
                None if disk.closed.iter().any(|c| i.path == *c || i.path.starts_with(c)) => {}
                // its links leave the disk while a file is in the bin
                None if i.how == "link" && trashed(&con, &i.file)? => {}
                None => missing.push(i),
            }
        }
        // what is left on the disk is not where Скриня knows it
        let mut at_new: Vec<(String, String, Disk)> = Vec::new();
        // sizes of those this look leaves for the next: one of them can be a file that is missing elsewhere
        let mut unread: BTreeSet<(bool, i64)> = BTreeSet::new();
        for (path, d) in std::mem::take(&mut disk.files) {
            if !go() {
                return Ok(out);
            }
            if fresh(&d) {
                *later = true;
                unread.insert((loose(&path), d.size));
                continue;
            }
            let p = items::on_disk(space, &volumes, &path);
            let file = match last(&path)? {
                Some((size, at, file)) if (size, at) == (d.size, d.at) => file,
                _ if path.ends_with(LINK_EXT) => match fs::read_to_string(&p).ok().and_then(|t| read_link(&t)) {
                    Some((file, _)) => file,
                    None => continue,
                },
                _ => match content(&p, &d) {
                    Some(f) => f,
                    None => {
                        *later = true;
                        unread.insert((loose(&path), d.size));
                        continue;
                    }
                },
            };
            at_new.push((path, file, d));
        }
        if !missing.is_empty() {
            // not there twice
            let from = Instant::now();
            while from.elapsed() < TWICE {
                if !go() {
                    return Ok(out);
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let mut gone: Vec<&Item> = Vec::new();
        for i in missing {
            // the journal of another device says where it went, and it is there
            if let Some(s) = items::said(&pen.st, &i.id)? {
                let at = s.lies.as_ref().filter(|_| s.bin.is_some()).unwrap_or(&s.path);
                let there = items::on_disk(space, &volumes, at);
                if s.gone.is_none() && *at != i.path && s.file == i.file {
                    if let Some((size, t)) = crate::notes::stamp(&there) {
                        at_new.retain(|(p, _, _)| p != at);
                        out.push(Find::AsSaid { id: i.id.clone(), disk: Disk { size, at: t } });
                        continue;
                    }
                }
            }
            gone.push(i);
        }
        for i in gone {
            // the same content at a new path is the same file: at a path of the same name first
            let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_owned();
            let same: Vec<usize> =
                (0..at_new.len()).filter(|n| at_new[*n].1 == i.file && loose(&at_new[*n].0) == (i.how == "loose")).collect();
            let pick = same.iter().copied().find(|n| name(&at_new[*n].0) == name(&i.path)).or(same.first().copied());
            match pick {
                Some(n) => {
                    let (to, _, d) = at_new.remove(n);
                    out.push(Find::Moved { id: i.id.clone(), to, disk: d });
                }
                None if unread.iter().any(|(l, s)| {
                    *l == (i.how == "loose") && (*l || sizes.get(&i.file) == Some(s))
                }) => {}
                None => out.push(Find::Missing { id: i.id.clone() }),
            }
        }
        out.extend(at_new.into_iter().map(|(path, file, disk)| Find::New { path, file, disk }));
        Ok(out)
    }
}

fn loose(path: &str) -> bool {
    LOOSE.iter().any(|l| path.strip_prefix(l).is_some_and(|r| r.starts_with('/')))
}

fn trashed(con: &Connection, file: &str) -> Result<bool> {
    Ok(con.prepare_cached("SELECT 1 FROM files WHERE id=? AND trashed_at IS NOT NULL")?.exists([file])?)
}

/// Скриня itself is moving many files now.
fn busy(con: &Connection) -> Result<bool> {
    Ok(con.prepare_cached("SELECT 1 FROM meta WHERE key='to_root_plan'")?.exists([])?)
}

// ---------------------------------------------------------------- recording what was found

fn log(con: &Connection, action: &str, file: &str, data: Value) -> Result<()> {
    let data = data.as_object().cloned().unwrap_or_default();
    // nobody of the archive's users did it
    journal::log(con, action, "file", &json!(file), Some(&data), None, None)
}

fn note_disk(con: &Connection, path: &str, file: &str, d: &Disk) -> Result<()> {
    con.prepare_cached("INSERT OR REPLACE INTO log_disk(path,size,at,file) VALUES(?,?,?,?)")?
        .execute(params![path, d.size, d.at, file])?;
    Ok(())
}

fn forget_disk(con: &Connection, path: &str) -> Result<()> {
    con.prepare_cached("DELETE FROM log_disk WHERE path=?")?.execute([path])?;
    Ok(())
}

fn is_still(p: &Path, d: &Disk) -> bool {
    crate::notes::stamp(p) == Some((d.size, d.at))
}

/// Paths that differ only in big and small letters are one file on many systems.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn record(con: &Connection, space: &Path, f: &Find, found: &mut Found) -> Result<()> {
    if busy(con)? {
        return Ok(());
    }
    let Some(pen) = Pen::new(con)? else { return Ok(()) };
    let volumes = items::volumes(con)?;
    let on_disk = |p: &str| items::on_disk(space, &volumes, p);
    // a place as this device knows it now, still where the look saw it
    let place = |id: &str| items::get(con, id);
    match f {
        Find::Same { path, file, disk } => note_disk(con, path, file, disk)?,
        Find::Moved { id, to, disk } => {
            let Some(i) = place(id)? else { return Ok(()) };
            let from = on_disk(&i.path);
            if i.gone.is_some() || i.bin.is_some() || !is_still(&on_disk(to), disk) {
                return Ok(());
            }
            if from.exists() && !same_name(&i.path, to) {
                return Ok(());
            }
            forget_disk(con, &i.path)?;
            note_disk(con, to, &i.file, disk)?;
            if i.how == "loose" {
                return move_loose(con, &i, to, found);
            }
            if !set_path(con, &volumes, &i, to)? {
                return Ok(());
            }
            if i.how.is_empty() {
                // the name and the folders are signals of what is on it
                queue::enqueue(con, "parse", &i.file, None, 20)?;
            }
            log(con, "moved", &i.file, json!({"from": i.path, "to": to}))?;
            found.moved += 1;
        }
        Find::Changed { id, file, disk, .. } => {
            let Some(i) = place(id)? else { return Ok(()) };
            if i.gone.is_some() || i.bin.is_some() || i.file == *file || !is_still(&on_disk(&i.path), disk) {
                return Ok(());
            }
            note_disk(con, &i.path, file, disk)?;
            let set = json!({"file": file, "size": disk.size, "was": i.file});
            items::put(con, &Item { file: file.clone(), ..i.clone() })?;
            let op = json!({"on": "item", "id": id, "set": set});
            if i.how != "loose" {
                change_content(con, &volumes, &i, file, disk)?;
                log(con, "changed", file, json!({"path": i.path, "was": i.file}))?;
            }
            capture::note(con, "op", &dumps(&op))?;
            found.changed += 1;
        }
        Find::Missing { id } => {
            let Some(i) = place(id)? else { return Ok(()) };
            if i.gone.is_some() || i.bin.is_some() || on_disk(&i.path).exists() {
                return Ok(());
            }
            forget_disk(con, &i.path)?;
            if i.how == "loose" {
                items::forget(con, id)?;
                let op = if hints::take_wrote(&on_disk(&i.path)) {
                    json!({"on": "item", "id": id, "del": true})
                } else {
                    json!({"on": "item", "id": id, "set": {"gone": now()}})
                };
                capture::note(con, "op", &dumps(&op))?;
                return Ok(());
            }
            lose(con, &volumes, &i)?;
            log(con, "missing", &i.file, json!({"path": i.path}))?;
            found.missing += 1;
        }
        Find::New { path, file, disk } => {
            if !is_still(&on_disk(path), disk) || known_path(con, &volumes, path)? {
                return Ok(());
            }
            note_disk(con, path, file, disk)?;
            if loose(path) {
                return new_loose(con, &pen, path, file, disk, found);
            }
            // another device's journal can know it already: then it is that place, with nothing new to say
            let mut said: Vec<(String, Map<String, Value>)> = Vec::new();
            for (id, t) in pen.st.about("item", file)? {
                if t.alive(&Read::new()) && items::get(con, &id)?.is_none() {
                    said.push((id, t.fields()));
                }
            }
            said.sort_by_key(|(id, f)| (f.get("path") != Some(&json!(path)), id.clone()));
            let known = said.first().map(|(id, _)| id.clone());
            new_file(con, space, &volumes, &pen, path, file, disk, known, found)?;
        }
        Find::AsSaid { id, disk } => {
            let (Some(i), Some(s)) = (place(id)?, items::said(&pen.st, id)?) else { return Ok(()) };
            let at = s.lies.as_ref().filter(|_| s.bin.is_some()).unwrap_or(&s.path);
            if !is_still(&on_disk(at), disk) {
                return Ok(());
            }
            forget_disk(con, i.lies.as_ref().unwrap_or(&i.path))?;
            note_disk(con, at, &s.file, disk)?;
            if s.how == "loose" {
                items::put(con, &s)?;
                return Ok(());
            }
            if !set_path(con, &volumes, &i, at)? {
                return Ok(());
            }
            let from = items::in_volume(&volumes, &s.path).map(|v| (v.0, v.2.to_owned()));
            match (&s.bin, from) {
                (Some(bin), Some((vid, from))) => con.execute(
                    "UPDATE files SET trashed_at=?2,extra=json_set(coalesce(extra,'{}'),'$.trash_from',json(?3)) WHERE id=?1",
                    params![s.file, bin, json!({vid.to_string(): from}).to_string()],
                )?,
                _ => con.execute(
                    "UPDATE files SET trashed_at=NULL,extra=json_remove(coalesce(extra,'{}'),'$.trash_from') WHERE id=?",
                    [&s.file],
                )?,
            };
            queue::enqueue(con, "regroup", "", None, 40)?;
            found.moved += 1;
        }
    }
    Ok(())
}

/// Whether the archive has a place at this path now.
fn known_path(con: &Connection, volumes: &[(i64, PathBuf, String)], path: &str) -> Result<bool> {
    if loose(path) {
        return Ok(con.prepare_cached("SELECT 1 FROM log_items WHERE path=? AND gone IS NULL")?.exists([path])?);
    }
    let Some((vid, _, rel)) = items::in_volume(volumes, path) else { return Ok(true) };
    Ok(con
        .prepare_cached(
            "SELECT 1 FROM locations l JOIN files f ON f.id=l.file_id WHERE l.volume_id=?1 AND replace(l.rel_path,'\\','/')=?2
             AND json_extract(f.extra,'$.gone') IS NULL
             UNION ALL SELECT 1 FROM extra_places WHERE volume_id=?1 AND replace(rel_path,'\\','/')=?2",
        )?
        .exists(params![vid, rel])?)
}

/// Give a place of the database another path.
fn set_path(con: &Connection, volumes: &[(i64, PathBuf, String)], i: &Item, to: &str) -> Result<bool> {
    let now = i.lies.as_ref().unwrap_or(&i.path);
    let (Some((vid, _, was)), Some((to_vid, _, rel))) = (items::in_volume(volumes, now), items::in_volume(volumes, to))
    else {
        return Ok(false);
    };
    let n = if i.how.is_empty() {
        con.prepare_cached(
            "UPDATE locations SET rel_path=?4,volume_id=?3 WHERE file_id=?1 AND volume_id=?2 AND replace(rel_path,'\\','/')=?5",
        )?
        .execute(params![i.file, vid, to_vid, rel, was])?
    } else {
        con.prepare_cached(
            "UPDATE OR IGNORE extra_places SET rel_path=?4,volume_id=?3 WHERE file_id=?1 AND volume_id=?2
             AND replace(rel_path,'\\','/')=?5",
        )?
        .execute(params![i.file, vid, to_vid, rel, was])?
    };
    Ok(n > 0)
}

/// A file's main place is missing: a copy of it takes its part, else the file leaves the pages. All that is
/// said of it stays and comes back with it.
fn lose(con: &Connection, volumes: &[(i64, PathBuf, String)], i: &Item) -> Result<()> {
    let Some((vid, _, rel)) = items::in_volume(volumes, &i.path) else { return Ok(()) };
    if !i.how.is_empty() {
        con.execute(
            "DELETE FROM extra_places WHERE volume_id=? AND replace(rel_path,'\\','/')=? AND file_id=?",
            params![vid, rel, i.file],
        )?;
        return Ok(());
    }
    if take_copy(con, &i.file)? {
        return Ok(());
    }
    con.execute(
        "UPDATE files SET trashed_at=coalesce(trashed_at,?2),extra=json_set(coalesce(extra,'{}'),'$.gone',?2) WHERE id=?1",
        params![i.file, now()],
    )?;
    queue::enqueue(con, "regroup", "", None, 40)?;
    Ok(())
}

/// Make a copy of a file its main place; `false` when it has none.
fn take_copy(con: &Connection, file: &str) -> Result<bool> {
    let copy: Option<(i64, String)> = con
        .query_row(
            "SELECT volume_id,rel_path FROM extra_places WHERE file_id=? AND kind='copy' ORDER BY rel_path LIMIT 1",
            [file],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((vid, rel)) = copy else { return Ok(false) };
    con.execute("DELETE FROM extra_places WHERE volume_id=? AND rel_path=?", params![vid, rel])?;
    con.execute("DELETE FROM locations WHERE file_id=?", [file])?;
    con.execute(
        "INSERT INTO locations(file_id,volume_id,rel_path,verified_at) VALUES(?,?,?,?)",
        params![file, vid, rel, now()],
    )?;
    Ok(true)
}

/// Other content is at a place now: a new record of the content takes the place, and what he said of the
/// file goes along.
fn change_content(con: &Connection, volumes: &[(i64, PathBuf, String)], i: &Item, file: &str, d: &Disk) -> Result<()> {
    let Some((vid, root, rel)) = items::in_volume(volumes, &i.path) else { return Ok(()) };
    let disk = root.join(rel);
    if !crate::read::exists(con, "files", file)? {
        // the file he added then, with other content
        let (batch, added): (Option<i64>, String) =
            con.query_row("SELECT batch_id,added_at FROM files WHERE id=?", [&i.file], |r| Ok((r.get(0)?, r.get(1)?)))?;
        skrynia_import::import::known_file(con, file, &disk, d.size as u64, batch, &added)?;
    }
    if i.how.is_empty() {
        con.execute("DELETE FROM locations WHERE file_id=? AND volume_id=?", params![i.file, vid])?;
        // the old content can still lie somewhere as a copy
        if !take_copy(con, &i.file)? {
            con.execute(
                "UPDATE files SET trashed_at=?2,extra=json_set(coalesce(extra,'{}'),'$.gone',?2,'$.became',?3) WHERE id=?1",
                params![i.file, now(), file],
            )?;
        }
    } else {
        con.execute(
            "DELETE FROM extra_places WHERE volume_id=? AND replace(rel_path,'\\','/')=?",
            params![vid, rel],
        )?;
    }
    place_file(con, vid, rel, file)?;
    carry(con, &i.file, file)?;
    con.execute(
        "INSERT OR IGNORE INTO origins(file_id,batch_id,path,rel,mtime,ctime,parent_file_id,seen_at)
         SELECT ?2,batch_id,path,rel,mtime,ctime,parent_file_id,seen_at FROM origins WHERE file_id=?1",
        params![i.file, file],
    )?;
    queue::enqueue(con, "regroup", "", None, 40)?;
    Ok(())
}

/// Put a file of the archive at a path: its main place, or one more when it has one already. A file that was
/// missing, or in the bin, is there again.
fn place_file(con: &Connection, vid: i64, rel: &str, file: &str) -> Result<bool> {
    let hidden: bool = con.query_row("SELECT trashed_at IS NOT NULL FROM files WHERE id=?", [file], |r| r.get(0))?;
    let placed = con.prepare_cached("SELECT 1 FROM locations WHERE file_id=?")?.exists([file])?;
    if placed && !hidden {
        con.execute(
            "INSERT OR IGNORE INTO extra_places(volume_id,rel_path,file_id,kind,made_at) VALUES(?,?,?,'copy',?)",
            params![vid, rel, file, now()],
        )?;
        return Ok(false);
    }
    con.execute("DELETE FROM locations WHERE file_id=?", [file])?;
    con.execute(
        "INSERT INTO locations(file_id,volume_id,rel_path,verified_at) VALUES(?,?,?,?)",
        params![file, vid, rel, now()],
    )?;
    if hidden {
        con.execute(
            "UPDATE files SET trashed_at=NULL,extra=json_remove(coalesce(extra,'{}'),'$.gone','$.became','$.trash_from')
             WHERE id=?",
            [file],
        )?;
    }
    Ok(hidden)
}

/// His words about `from` are his words about `to` too, unless he said something about `to` already.
fn carry(con: &Connection, from: &str, to: &str) -> Result<()> {
    con.execute(
        "INSERT OR IGNORE INTO user_labels(file_id,label_id,user_id,yes,how,at)
         SELECT ?2,label_id,user_id,yes,how,at FROM user_labels WHERE file_id=?1",
        [from, to],
    )?;
    let old = crate::read::fact(con, from)?.unwrap_or_default();
    let new = crate::read::fact(con, to)?.unwrap_or_default();
    let extra: Option<String> = con.query_row("SELECT extra FROM files WHERE id=?", [to], |r| r.get(0))?;
    let mut ex: Map<String, Value> = extra
        .and_then(|e| serde_json::from_str::<Value>(&e).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    for (field, key) in crate::read::FACTS {
        // which of two copies he chose was about the old picture
        if let Some(v) = old.get(field).filter(|_| field != "chose" && !new.contains_key(field)) {
            ex.insert(key.to_owned(), v.clone());
        }
    }
    con.execute("UPDATE files SET extra=? WHERE id=?", params![dumps(&Value::Object(ex)), to])?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn new_file(
    con: &Connection,
    space: &Path,
    volumes: &[(i64, PathBuf, String)],
    pen: &Pen,
    path: &str,
    file: &str,
    d: &Disk,
    known: Option<String>,
    found: &mut Found,
) -> Result<()> {
    let Some((vid, root, rel)) = items::in_volume(volumes, path) else { return Ok(()) };
    let have = crate::read::exists(con, "files", file)?;
    if path.ends_with(LINK_EXT) {
        // Скриня's own link to a file it has
        if have {
            con.execute(
                "INSERT OR IGNORE INTO extra_places(volume_id,rel_path,file_id,kind,made_at) VALUES(?,?,?,'link',?)",
                params![vid, rel, file, now()],
            )?;
        }
        return Ok(());
    }
    if let (Some(id), false) = (&known, have) {
        if let Some(s) = items::said(&pen.st, id)? {
            let f = pen.st.thing("item", id)?.map(|t| t.fields()).unwrap_or_default();
            if s.how != "link" {
                // the folder can be behind the journal: a file moved or put in the bin on another device lies
                // here as it did. That is how this device has it, and no word of anybody
                let here = Item { path: path.to_owned(), bin: None, lies: None, gone: None, ..s.clone() };
                adopt(pen, space, &here, &f)?;
                if s.gone.is_some() {
                    // said to be missing, and it is here
                    let op = json!({"on": "item", "id": id, "set": {"gone": Value::Null}});
                    capture::note(con, "op", &dumps(&op))?;
                }
                found.new += 1;
                return Ok(());
            }
        }
    }
    if !have {
        skrynia_import::import::known_file(con, file, &root.join(rel), d.size as u64, None, &now())?;
    }
    let back = place_file(con, vid, rel, file)?;
    if !have {
        // where it was found stands for where it came from: the name and the folders are signals
        let mtime = skrynia_import::pytime::iso_ts(d.at as f64 / 1e6);
        con.execute(
            "INSERT OR IGNORE INTO origins(file_id,batch_id,path,rel,mtime,ctime,parent_file_id,seen_at) VALUES(?,NULL,?,?,?,NULL,NULL,?)",
            params![file, root.join(rel).to_string_lossy(), rel, mtime, now()],
        )?;
    }
    log(con, if back { "returned" } else { "found" }, file, json!({"to": path}))?;
    queue::enqueue(con, "regroup", "", None, 40)?;
    if back {
        found.back += 1;
    } else {
        found.new += 1;
    }
    Ok(())
}

// ---------------------------------------------------------------- notes and recordings

fn new_loose(con: &Connection, pen: &Pen, path: &str, file: &str, d: &Disk, found: &mut Found) -> Result<()> {
    let base = items::new_id(path, "loose");
    let mut id = base.clone();
    let mut n = 2;
    // a note that was here before and lies elsewhere now keeps its id
    while items::get(con, &id)?.is_some_and(|i| i.path != path)
        || items::said(&pen.st, &id)?.is_some_and(|i| i.path != path && i.gone.is_none())
    {
        id = format!("{base}-{n}");
        n += 1;
    }
    let i = Item { id: id.clone(), path: path.to_owned(), file: file.to_owned(), how: "loose".into(), ..Item::default() };
    let said = pen.st.thing("item", &id)?.filter(|t| t.alive(&Read::new())).map(|t| t.fields()).unwrap_or_default();
    items::put(con, &i)?;
    let mut want = items::fields(&i);
    want.insert("size".into(), json!(d.size));
    let mut set = capture::difference(&said, !said.is_empty(), &want);
    if set.contains_key("path") {
        set.insert("added".into(), json!(now()));
    }
    set.shift_remove("batch");
    if said.contains_key("added") {
        set.shift_remove("added");
    }
    if !set.is_empty() {
        capture::note(con, "op", &dumps(&json!({"on": "item", "id": id, "set": set})))?;
    }
    found.new += 1;
    Ok(())
}

fn move_loose(con: &Connection, i: &Item, to: &str, found: &mut Found) -> Result<()> {
    items::put(con, &Item { path: to.to_owned(), ..i.clone() })?;
    capture::note(con, "op", &dumps(&json!({"on": "item", "id": i.id, "set": {"path": to}})))?;
    found.moved += 1;
    Ok(())
}

/// Every file of a folder on the disk with its content, for tests.
pub fn contents(root: &Path) -> BTreeSet<(String, String)> {
    let mut w = Walk { files: BTreeMap::new(), closed: Vec::new() };
    walk(root, "", &mut w);
    w.files
        .keys()
        .filter_map(|p| Some((p.clone(), sha256_file(&root.join(p.trim_start_matches('/'))).ok()?)))
        .collect()
}
