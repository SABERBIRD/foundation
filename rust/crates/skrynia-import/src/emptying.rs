//! The bin empties itself (docs/decisions.md, "The trash empties itself"): a file is erased when it has been in
//! the bin for the chosen number of days, or when the bin is larger than the chosen size, the oldest first.
//!
//! An erase cannot be undone, so whatever is not certain stays:
//!
//! - only a file that lies in the hidden `.trash` folder of the space **and** is in the bin by the database **and**
//!   has the size it had is erased; nothing else in the space is ever touched;
//! - days are counted by adding up the time between looks ([`Clock`]), so a wrong clock erases nothing early;
//! - a file whose stay in the bin began before this rule begins it at the first look;
//! - each file is checked once more inside the write that erases it, after his own actions, which go first.
//!
//! [`run`] is one look with the erasing it calls for; [`look`] only says what would go. What was erased leaves
//! the pages as a file missing from the folder does: what he said of it stays, and comes back with the same content.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_store::{hints, journal, now, queue, Archive, Priority, Result, Writer};

use crate::places;
use crate::trash::TRASH;

/// His choices of time, in days; 0: never.
pub const DAYS: [i64; 10] = [0, 1, 3, 7, 14, 21, 30, 60, 90, 333];
/// His choices of size, in GB of 1024³ bytes (as the window counts); 0: no limit.
pub const SIZES: [i64; 5] = [0, 4, 16, 32, 256];

const DAY: i64 = 86_400;
const WEEK: i64 = 7 * DAY;
const GB: i64 = 1 << 30;
/// A clock put back by no more than this is only being set right.
const SLACK: i64 = 300;
/// A file just deleted is not erased for its size: «Повернути» has to work.
const JUST_NOW: i64 = 600;
/// The most files one write erases, and about how long it may take: his own actions wait behind it.
const TOGETHER: usize = 100;
const AT_MOST: Duration = Duration::from_millis(200);
/// How many names of erased files a line of the journal carries.
const NAMES: usize = 50;

const DAYS_KEY: &str = "bin_days";
const SIZE_KEY: &str = "bin_gb";
const CLOCK_KEY: &str = "bin_clock";

// ---------------------------------------------------------------- his choice

/// When a file leaves the bin for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    /// After so many days; 0: never.
    pub days: i64,
    /// When the bin is larger than so many GB; 0: no limit.
    pub gb: i64,
}

impl Default for Rule {
    fn default() -> Self {
        Rule { days: 30, gb: 0 }
    }
}

impl Rule {
    /// The choice kept in the space's database on this device. One that cannot be read erases nothing.
    pub fn read(con: &Connection) -> Result<Rule> {
        let one = |key: &str, usual: i64, all: &[i64]| -> Result<i64> {
            Ok(match meta(con, key)? {
                None => usual,
                Some(v) => v.trim().parse().ok().filter(|n| all.contains(n)).unwrap_or(0),
            })
        };
        let usual = Rule::default();
        Ok(Rule { days: one(DAYS_KEY, usual.days, &DAYS)?, gb: one(SIZE_KEY, usual.gb, &SIZES)? })
    }

    pub fn save(&self, con: &Connection) -> Result<()> {
        set_meta(con, DAYS_KEY, &self.days.to_string())?;
        set_meta(con, SIZE_KEY, &self.gb.to_string())
    }

    /// One of his choices, not any number.
    pub fn is_known(&self) -> bool {
        DAYS.contains(&self.days) && SIZES.contains(&self.gb)
    }

    /// Whether this rule can erase something that `other` keeps.
    pub fn stricter_than(&self, other: &Rule) -> bool {
        let shorter = self.days > 0 && (other.days == 0 || self.days < other.days);
        let smaller = self.gb > 0 && (other.gb == 0 || self.gb < other.gb);
        shorter || smaller
    }
}

fn meta(con: &Connection, key: &str) -> Result<Option<String>> {
    Ok(con
        .query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get::<_, Option<String>>(0))
        .optional()?
        .flatten())
}

fn set_meta(con: &Connection, key: &str, value: &str) -> Result<()> {
    con.execute("INSERT OR REPLACE INTO meta(key,value) VALUES(?,?)", [key, value])?;
    Ok(())
}

// ---------------------------------------------------------------- the time that went by

/// Counts time by adding up the steps between looks, in seconds. A step of more than a week (Скриня was closed for
/// long, or the date was changed) counts as a week. A clock set back adds nothing, and neither do the next two such
/// steps after it: they are the clock being set right, or jumping again. So whatever a clock does, files stay longer
/// than they should, or at most a week shorter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clock {
    /// The time counted so far.
    pub counted: i64,
    /// What the clock said at the last look.
    last: i64,
    /// How many long steps are not believed yet: it was set back, or nothing is known of it.
    doubt: i64,
}

impl Clock {
    pub fn new(now: i64) -> Clock {
        Clock { counted: 0, last: now, doubt: DOUBT }
    }

    /// The clock says `now`. How much time that adds.
    pub fn tick(&mut self, now: i64) -> i64 {
        let step = now - self.last;
        if step < 0 {
            if step < -SLACK {
                (self.last, self.doubt) = (now, DOUBT);
            }
            return 0;
        }
        self.last = now;
        let add = match step {
            0..=WEEK => step,
            _ if self.doubt > 0 => {
                self.doubt -= 1;
                0
            }
            _ => WEEK,
        };
        self.counted += add;
        add
    }

    fn read(con: &Connection) -> Result<Option<Clock>> {
        let Some(v) = meta(con, CLOCK_KEY)?.and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
            return Ok(None);
        };
        Ok(match (v["counted"].as_i64(), v["last"].as_i64(), v["doubt"].as_i64()) {
            (Some(counted), Some(last), Some(doubt)) => Some(Clock { counted, last, doubt }),
            _ => None,
        })
    }

    fn save(&self, con: &Connection) -> Result<()> {
        let v = json!({"counted": self.counted, "last": self.last, "doubt": self.doubt});
        set_meta(con, CLOCK_KEY, &v.to_string())
    }
}

/// The most long steps ahead a wrong clock takes without being set back: from an old date to the right one, and on.
const DOUBT: i64 = 2;

/// The device's clock, in seconds.
pub fn clock_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// A time as the archive writes it, in seconds.
fn seconds(at: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(at).ok().map(|t| t.timestamp())
}

// ---------------------------------------------------------------- what lies in the bin

/// Make the table if it is not there yet. One row is one stay of a file in the bin: `put` is when it went there
/// as the database says it, so a file taken out and put in again begins a new stay; `begun` is the counted time
/// ([`Clock`]) it began at; `seen`: 0 never seen on the disk, 1 there at the last look, 2 not there at one look.
fn ensure(con: &Connection) -> Result<()> {
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS bin_stays(
            key TEXT PRIMARY KEY,
            file_id TEXT,
            volume_id INTEGER,
            rel_path TEXT,
            size INTEGER NOT NULL,
            put TEXT NOT NULL,
            begun INTEGER,
            seen INTEGER NOT NULL DEFAULT 0
        );",
    )?;
    Ok(())
}

fn has_table(con: &Connection) -> Result<bool> {
    Ok(con.prepare_cached("SELECT 1 FROM sqlite_master WHERE type='table' AND name='bin_stays'")?.exists([])?)
}

/// A file went into `.trash` that the archive has no record of there (a copy he took away, an unknown file he
/// replaced): remembered, so that it leaves by the same rule. `rel` is its place in the volume.
pub fn remember(con: &Connection, volume_id: i64, root: &Path, rel: &str) -> Result<()> {
    let Some(size) = in_trash(root, rel).and_then(|at| fs::symlink_metadata(at).ok()).map(|m| m.len() as i64) else {
        return Ok(());
    };
    ensure(con)?;
    con.execute(
        "INSERT OR REPLACE INTO bin_stays(key,volume_id,rel_path,size,put,seen) VALUES(?,?,?,?,?,1)",
        params![format!("{volume_id}:{rel}"), volume_id, rel, size, now()],
    )?;
    Ok(())
}

/// The path of a file right in `.trash` of a volume; `None` for any other place, whatever it is made of.
fn in_trash(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.replace('\\', "/");
    let name = rel.strip_prefix(TRASH)?.strip_prefix('/')?;
    // Скриня puts files right into the folder. Nothing that leads out of it, and no `C:` that would begin a path of
    // its own on Windows
    if name.is_empty() || name.contains('/') || name == "." || name == ".." || (cfg!(windows) && name.contains(':')) {
        return None;
    }
    Some(root.join(TRASH).join(name))
}

/// Whether the file is on the disk. Only a `.trash` that is a folder of the volume itself says anything: not one of a
/// disk that is not connected, nor a link to another place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum There {
    Yes,
    No,
    Unknown,
}

fn there(root: &Path, at: &Path, size: i64) -> There {
    if !fs::symlink_metadata(root.join(TRASH)).is_ok_and(|m| m.is_dir()) {
        return There::Unknown;
    }
    match fs::symlink_metadata(at) {
        Ok(m) if m.is_file() && m.len() as i64 == size => There::Yes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => There::No,
        // another file under its name, or one that cannot be looked at
        _ => There::Unknown,
    }
}

/// One file in the bin.
#[derive(Debug, Clone)]
struct InBin {
    key: String,
    /// `None`: the archive has no record of it (see [`remember`]).
    file: Option<String>,
    put: String,
    /// The bytes of one place.
    size: i64,
    /// Where it lies on the disk.
    at: Vec<(PathBuf, PathBuf)>,
}

impl InBin {
    fn there(&self) -> There {
        let all: Vec<There> = self.at.iter().map(|(root, at)| there(root, at, self.size)).collect();
        if all.contains(&There::Unknown) {
            There::Unknown
        } else if all.contains(&There::Yes) {
            There::Yes
        } else {
            There::No
        }
    }

    fn bytes(&self) -> i64 {
        self.size * self.at.len() as i64
    }
}

/// The files of the archive that are in the bin and lie in `.trash`, all of their places; `only` one of them.
fn files(con: &Connection, only: Option<&str>) -> Result<Vec<InBin>> {
    let which = if only.is_some() { "f.id=?1" } else { "?1 IS NULL" };
    let mut st = con.prepare_cached(&format!(
        "SELECT f.id, f.size, f.trashed_at, v.path, l.rel_path FROM files f
         JOIN locations l ON l.file_id=f.id JOIN volumes v ON v.id=l.volume_id
         WHERE f.trashed_at IS NOT NULL AND {which} AND json_extract(f.extra,'$.gone') IS NULL
         ORDER BY f.id, l.volume_id"
    ))?;
    let rows = st
        .query_map([only], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out: Vec<InBin> = Vec::new();
    // files with a place that is not in the bin's folder: the bin has no hold of them
    let mut apart: Vec<String> = Vec::new();
    for (id, size, put, root, rel) in rows {
        let root = PathBuf::from(root);
        let Some(at) = in_trash(&root, &rel) else {
            apart.push(id);
            continue;
        };
        match out.last_mut() {
            Some(f) if f.key == id => f.at.push((root, at)),
            _ => out.push(InBin { key: id.clone(), file: Some(id), put, size, at: vec![(root, at)] }),
        }
    }
    out.retain(|f| !apart.contains(&f.key));
    Ok(out)
}

/// What Скриня put in `.trash` with no record of it in the archive ([`remember`]).
fn strays(con: &Connection, only: Option<&str>) -> Result<Vec<InBin>> {
    if !has_table(con)? {
        return Ok(Vec::new());
    }
    let rows = con
        .prepare_cached(
            "SELECT s.key, s.size, s.put, v.path, s.rel_path, s.volume_id FROM bin_stays s JOIN volumes v ON v.id=s.volume_id
             WHERE s.file_id IS NULL AND (?1 IS NULL OR s.key=?1) ORDER BY s.key",
        )?
        .query_map([only], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    // a file of the archive that has such a place now is not a stray
    let taken: HashSet<(i64, String)> = con
        .prepare_cached(
            "SELECT volume_id, replace(rel_path,'\\','/') FROM locations WHERE substr(rel_path,1,length(?1))=?1",
        )?
        .query_map([TRASH], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (key, size, put, root, rel, vid) in rows {
        let root = PathBuf::from(root);
        let at = in_trash(&root, &rel);
        if let (Some(at), false) = (at, taken.contains(&(vid, rel))) {
            out.push(InBin { key, file: None, put, size, at: vec![(root, at)] });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- one look

/// Why a file goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Time,
    Size,
}

/// A file that has to go.
#[derive(Debug, Clone)]
pub struct Due {
    key: String,
    put: String,
    pub why: Why,
    pub bytes: i64,
}

/// What a look found.
#[derive(Debug, Clone, Default)]
pub struct Look {
    pub due: Vec<Due>,
    /// How much lies in the bin's folder now, and in how many files.
    pub files: usize,
    pub bytes: i64,
    /// Files that left the bin's folder without Скриня: they are not in the bin any more.
    pub gone: usize,
}

#[derive(PartialEq, Eq)]
struct Stay {
    put: String,
    size: i64,
    begun: Option<i64>,
    seen: i64,
}

/// Look at the bin and count the time that went by; says what would go by `rule` (by his choice when `None`), and
/// erases nothing. `just_now`: also count the files that wait a few minutes yet because they were just deleted.
pub fn look(writer: &Writer, rule: Option<Rule>, just_now: bool) -> Result<Look> {
    look_at(writer, clock_now(), rule, just_now)
}

/// [`look`] when the clock says `now`.
pub fn look_at(writer: &Writer, now: i64, rule: Option<Rule>, just_now: bool) -> Result<Look> {
    // the disk is read beside the writer, so nothing waits for a slow one
    let found = {
        let con = Archive::reader(writer.path())?;
        let mut all = files(&con, None)?;
        all.extend(strays(&con, None)?);
        all.into_iter().map(|f| { let t = f.there(); (f, t) }).collect::<Vec<_>>()
    };
    writer.submit_quietly(Priority::Background, move |con| note(con, now, &found, rule, just_now)).wait()
}

fn note(con: &Connection, now: i64, found: &[(InBin, There)], rule: Option<Rule>, just_now: bool) -> Result<Look> {
    ensure(con)?;
    let chosen = Rule::read(con)?;
    let rule = rule.unwrap_or(chosen);
    let busy = busy(con)?;
    let (clock, added) = match Clock::read(con)? {
        Some(mut c) => {
            let added = c.tick(now);
            (c, added)
        }
        None => {
            // the first look at this bin: every stay begins now
            con.execute("UPDATE bin_stays SET begun=NULL", [])?;
            (Clock::new(now), 0)
        }
    };
    clock.save(con)?;
    let mut known: HashMap<String, Stay> = con
        .prepare_cached("SELECT key,put,size,begun,seen FROM bin_stays")?
        .query_map([], |r| Ok((r.get(0)?, Stay { put: r.get(1)?, size: r.get(2)?, begun: r.get(3)?, seen: r.get(4)? })))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Look::default();
    let mut all: Vec<(&InBin, i64)> = Vec::new();
    for (f, there) in found {
        let stay = known.remove(&f.key).filter(|s| s.put == f.put);
        let begun = stay.as_ref().and_then(|s| s.begun).unwrap_or_else(|| {
            // it went there since the last look: as long ago as it says, and no longer than was counted
            let ago = seconds(&f.put).map_or(0, |put| now - put);
            clock.counted - ago.clamp(0, added)
        });
        let was = stay.as_ref().map_or(0, |s| s.seen);
        let over = chosen.days > 0 && clock.counted - begun >= chosen.days * DAY;
        let seen = match there {
            There::Yes => 1,
            There::No if !busy => {
                // its file left the bin's folder without Скриня: believed when it is not there twice. One that
                // never was there (its file may still be on its way from another device) leaves in its time
                if was == 2 || (was == 0 && over) {
                    // he may have taken it out, or put it back, since it was looked for
                    if now_there(con, f)? != Some(There::No) {
                        continue;
                    }
                    if out.gone == 0 {
                        hints::by_itself(con)?;
                    }
                    settle(con, f)?;
                    out.gone += 1;
                    continue;
                }
                if was == 1 { 2 } else { was }
            }
            _ => was,
        };
        let is = Stay { put: f.put.clone(), size: f.bytes(), begun: Some(begun), seen };
        if stay.as_ref() != Some(&is) {
            con.prepare_cached(match f.file {
                Some(_) => {
                    "INSERT INTO bin_stays(key,file_id,size,put,begun,seen) VALUES(?1,?2,?3,?4,?5,?6)
                     ON CONFLICT(key) DO UPDATE SET size=?3,put=?4,begun=?5,seen=?6"
                }
                None => "UPDATE bin_stays SET file_id=?2,size=?3,put=?4,begun=?5,seen=?6 WHERE key=?1",
            })?
            .execute(params![f.key, f.file, is.size, is.put, begun, seen])?;
        }
        if *there == There::Yes {
            out.files += 1;
            out.bytes += f.bytes();
            all.push((f, begun));
        }
    }
    // stays that ended: taken out, or gone with their files
    for key in known.keys() {
        con.prepare_cached("DELETE FROM bin_stays WHERE key=? AND file_id IS NOT NULL")?.execute([key])?;
    }
    if busy {
        return Ok(out);
    }
    let due = |f: &InBin, why| Due { key: f.key.clone(), put: f.put.clone(), why, bytes: f.bytes() };
    let mut left = out.bytes;
    if rule.days > 0 {
        all.retain(|(f, begun)| {
            let goes = clock.counted - begun >= rule.days * DAY;
            if goes {
                left -= f.bytes();
                out.due.push(due(f, Why::Time));
            }
            !goes
        });
    }
    if rule.gb > 0 {
        // the oldest first; of those that began together (all that lay there before the rule), by when he deleted them
        all.sort_by(|(a, x), (b, y)| (x, seconds(&a.put), &a.key).cmp(&(y, seconds(&b.put), &b.key)));
        for (f, _) in all {
            if left <= rule.gb * GB {
                break;
            }
            let fresh = seconds(&f.put).is_some_and(|put| (0..JUST_NOW).contains(&(now - put)));
            if just_now || !fresh {
                left -= f.bytes();
                out.due.push(due(f, Why::Size));
            }
        }
    }
    Ok(out)
}

/// Whether the bytes of a file are in the bin's folder at this moment; `None` when that stay in the bin is over.
fn now_there(con: &Connection, f: &InBin) -> Result<Option<There>> {
    Ok(again(con, &f.key, &f.put)?.map(|f| f.there()))
}

/// The same stay of a file in the bin, as the database has it at this moment.
fn again(con: &Connection, key: &str, put: &str) -> Result<Option<InBin>> {
    let mut all = files(con, Some(key))?;
    all.extend(strays(con, Some(key))?);
    Ok(all.into_iter().find(|f| f.put == put))
}

/// Скриня itself is moving the files of the archive now.
fn busy(con: &Connection) -> Result<bool> {
    Ok(con.prepare_cached("SELECT 1 FROM meta WHERE key='to_root_plan'")?.exists([])?)
}

/// How many bytes lie in the bin's folder, by the database.
pub fn holds(con: &Connection) -> Result<i64> {
    Ok(files(con, None)?.iter().chain(&strays(con, None)?).map(InBin::bytes).sum())
}

/// How many whole days each file of the bin has left by his choice; no entry for a file that does not leave by
/// time. `None`: files are never erased by time.
pub fn days_left(con: &Connection) -> Result<Option<BTreeMap<String, i64>>> {
    let rule = Rule::read(con)?;
    if rule.days == 0 {
        return Ok(None);
    }
    let clock = Clock::read(con)?;
    let begun: HashMap<String, (String, Option<i64>)> = if has_table(con)? {
        con.prepare_cached("SELECT key,put,begun FROM bin_stays WHERE file_id IS NOT NULL")?
            .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect::<rusqlite::Result<_>>()?
    } else {
        HashMap::new()
    };
    Ok(Some(
        files(con, None)?
            .into_iter()
            .map(|f| {
                let been = match (begun.get(&f.key), &clock) {
                    (Some((put, Some(b))), Some(c)) if *put == f.put => c.counted - b,
                    // put there since the last look
                    _ => 0,
                };
                let left = rule.days * DAY - been;
                (f.key, left.max(0).div_euclid(DAY) + i64::from(left.max(0) % DAY > 0))
            })
            .collect(),
    ))
}

// ---------------------------------------------------------------- erasing

/// What an emptying did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Done {
    pub files: usize,
    pub bytes: i64,
    /// Files that could not be erased now (another program holds them): the next look tries again.
    pub failed: usize,
    /// Files that had left the bin's folder without Скриня.
    pub gone: usize,
}

/// Takes one file off the disk.
pub type Remove = fn(&Path) -> io::Result<()>;

/// Originals are read-only, and Windows does not delete such a file until it is let go.
pub fn remove_file(at: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut p = fs::metadata(at)?.permissions();
        if p.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            p.set_readonly(false);
            fs::set_permissions(at, p)?;
            return fs::remove_file(at).inspect_err(|_| crate::import::make_read_only(at));
        }
    }
    fs::remove_file(at)
}

/// One look at the bin, and what has to go is erased. `go` is asked whether to go on; stopping at any point leaves the
/// rest for the next look.
pub fn run(writer: &Writer, go: &mut dyn FnMut() -> bool) -> Result<Done> {
    run_at(writer, clock_now(), go, remove_file)
}

/// [`run`] when the clock says `now`, with another way to take files off the disk (for tests).
pub fn run_at(writer: &Writer, now: i64, go: &mut dyn FnMut() -> bool, remove: Remove) -> Result<Done> {
    // the choice this look goes by: a change of it meanwhile stops the emptying
    let rule = Rule::read(&Archive::reader(writer.path())?)?;
    let look = look_at(writer, now, Some(rule), false)?;
    let mut done = Done { gone: look.gone, ..Done::default() };
    let mut left = look.due;
    while !left.is_empty() && go() {
        let some: Vec<Due> = left.iter().take(TOGETHER).cloned().collect();
        let (tried, part) =
            writer.submit(Priority::Background, move |con| erase(con, rule, &some, remove)).wait()?;
        done.files += part.files;
        done.bytes += part.bytes;
        done.failed += part.failed;
        if tried == 0 {
            break;
        }
        left.drain(..tried);
    }
    Ok(done)
}

/// Erase some of the files in one write: how many were looked at (0: stop here), and what was done.
fn erase(con: &Connection, rule: Rule, due: &[Due], remove: Remove) -> Result<(usize, Done)> {
    // he chose something else, or his files are being moved: what is due is worked out again
    if Rule::read(con)? != rule || busy(con)? {
        return Ok((0, Done::default()));
    }
    hints::by_itself(con)?;
    let began = Instant::now();
    let mut done = Done::default();
    let mut names: BTreeMap<&str, (usize, i64, Vec<String>)> = BTreeMap::new();
    let mut tried = 0;
    let mut total = total(con)?;
    for d in due {
        tried += 1;
        if d.why == Why::Size && total <= rule.gb * GB {
            // he took something out meanwhile, and it fits now
            continue;
        }
        con.execute_batch("SAVEPOINT bin_one")?;
        match one(con, d, remove) {
            Ok(Some(name)) => {
                done.files += 1;
                done.bytes += d.bytes;
                total -= d.bytes;
                let why = names.entry(if d.why == Why::Time { "time" } else { "size" }).or_default();
                why.0 += 1;
                why.1 += d.bytes;
                if why.2.len() < NAMES {
                    why.2.push(name);
                }
            }
            Ok(None) => {}
            Err(e) => {
                con.execute_batch("ROLLBACK TO bin_one")?;
                done.failed += 1;
                eprintln!("кошик: файл не стерто: {e}");
            }
        }
        con.execute_batch("RELEASE bin_one")?;
        if began.elapsed() > AT_MOST {
            break;
        }
    }
    for (why, (files, bytes, names)) in names {
        let data = json!({"why": why, "days": rule.days, "gb": rule.gb, "files": files, "bytes": bytes, "names": names});
        // nobody of the archive's users did it
        journal::log(con, "bin-emptied", "bin", &json!("bin"), data.as_object(), None, None)?;
    }
    Ok((tried, done))
}

/// How much of what was on the disk at the last look is still in the bin.
fn total(con: &Connection) -> Result<i64> {
    Ok(con.query_row(
        "SELECT coalesce(sum(s.size),0) FROM bin_stays s WHERE s.seen=1 AND (s.file_id IS NULL OR EXISTS(
           SELECT 1 FROM files f WHERE f.id=s.file_id AND f.trashed_at=s.put AND json_extract(f.extra,'$.gone') IS NULL))",
        [],
        |r| r.get(0),
    )?)
}

/// Erase one file if it is still where the look saw it, in the same stay; its name, or `None` when it stays.
fn one(con: &Connection, d: &Due, remove: Remove) -> Result<Option<String>> {
    let Some(f) = again(con, &d.key, &d.put)?.filter(|f| f.there() == There::Yes) else { return Ok(None) };
    let name = f.at[0].1.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // the record first: when it cannot be changed, the file is still whole
    settle(con, &f)?;
    for (_, at) in &f.at {
        match remove(at) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(Some(name))
}

/// The bytes of a file in the bin are gone: it leaves the bin. A copy he made of it elsewhere takes its part; else it is a
/// file missing from the folder, of which all he said is kept.
fn settle(con: &Connection, f: &InBin) -> Result<()> {
    con.prepare_cached("DELETE FROM bin_stays WHERE key=?")?.execute([&f.key])?;
    let Some(id) = &f.file else { return Ok(()) };
    places::ensure(con)?;
    // its links left the folders when it went to the bin
    con.execute("DELETE FROM extra_places WHERE file_id=? AND kind='link'", [id])?;
    if places::take_copy(con, id)? {
        con.execute(
            "UPDATE files SET trashed_at=NULL,extra=json_remove(coalesce(extra,'{}'),'$.trash_from') WHERE id=?",
            [id],
        )?;
    } else {
        con.execute(
            "UPDATE files SET extra=json_set(coalesce(extra,'{}'),'$.gone',?2) WHERE id=?1",
            params![id, now()],
        )?;
        con.execute("DELETE FROM tasks WHERE file_id=? AND state='queued'", [id])?;
    }
    queue::enqueue(con, "regroup", "", None, 40)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000;

    /// Looks every six hours for `days`; how much time was counted.
    fn on(c: &mut Clock, at: &mut i64, days: i64) -> i64 {
        let was = c.counted;
        for _ in 0..days * 4 {
            *at += DAY / 4;
            c.tick(*at);
        }
        c.counted - was
    }

    #[test]
    fn ordinary_days_are_counted_as_they_are() {
        let (mut c, mut at) = (Clock::new(T0), T0);
        assert_eq!(on(&mut c, &mut at, 30), 30 * DAY);
        // looked at twice in the same second, and a clock set right by a minute
        assert_eq!(c.tick(at), 0);
        assert_eq!(c.tick(at - 60), 0);
        assert_eq!(c.tick(at + 60), 60);
        // closed for five days
        assert_eq!(c.tick(at + 60 + 5 * DAY), 5 * DAY);
    }

    #[test]
    fn a_date_set_ahead_and_back_counts_a_week_at_most() {
        let (mut c, mut at) = (Clock::new(T0), T0);
        on(&mut c, &mut at, 2);
        c.doubt = 0;
        // ten years ahead, and right again an hour later; then the same again and again
        for i in 0..20 {
            assert_eq!(c.tick(at + 3650 * DAY), if i == 0 { WEEK } else { 0 });
            assert_eq!(c.tick(at + 3650 * DAY + 60), 60);
            at += 3600;
            assert_eq!(c.tick(at), 0);
        }
        let counted = c.counted;
        assert_eq!(on(&mut c, &mut at, 20), 20 * DAY);
        assert_eq!(counted, 2 * DAY + WEEK + 20 * 60);
    }

    #[test]
    fn a_clock_that_starts_from_an_old_date_never_adds_the_years_between() {
        // the battery of the clock is empty: every start says 1970 until the network sets it right
        let (mut c, mut at) = (Clock::new(1000), T0);
        assert_eq!(c.tick(1000 + 600), 600);
        assert_eq!(c.tick(at), 0);
        for _ in 0..30 {
            assert_eq!(on(&mut c, &mut at, 1), DAY);
            assert_eq!(c.tick(1000), 0);
            assert_eq!(c.tick(1000 + 600), 600);
            at += DAY;
            assert_eq!(c.tick(at), 0);
        }
        assert_eq!(c.counted, 600 + 30 * (DAY + 600), "sixty days went by");
    }

    #[test]
    fn closed_for_long_counts_a_week_each_time() {
        let (mut c, mut at) = (Clock::new(T0), T0);
        // the first times nothing is known of the clock yet
        for _ in 0..DOUBT {
            at += 100 * DAY;
            assert_eq!(c.tick(at), 0);
        }
        for _ in 0..5 {
            assert_eq!(on(&mut c, &mut at, 1), DAY);
            at += 14 * DAY;
            assert_eq!(c.tick(at), WEEK);
        }
        // up to a week it is the time that went by
        assert_eq!(c.tick(at + WEEK), WEEK);
        assert_eq!(c.counted, 47 * DAY);
    }

    fn archive() -> (tempfile::TempDir, Archive) {
        let dir = tempfile::tempdir().unwrap();
        let a = Archive::create(dir.path().join("skrynia.sqlite")).unwrap();
        (dir, a)
    }

    #[test]
    fn his_choice_is_thirty_days_until_he_makes_one_and_one_that_cannot_be_read_erases_nothing() {
        let (_d, mut a) = archive();
        assert_eq!(Rule::read(a.connection()).unwrap(), Rule { days: 30, gb: 0 });
        a.write(|con| Rule { days: 333, gb: 16 }.save(con)).unwrap();
        assert_eq!(Rule::read(a.connection()).unwrap(), Rule { days: 333, gb: 16 });
        for odd in ["", "-1", "2", "30 діб", "1000000000000000000000"] {
            a.write(|con| {
                set_meta(con, DAYS_KEY, odd)?;
                set_meta(con, SIZE_KEY, odd)
            })
            .unwrap();
            assert_eq!(Rule::read(a.connection()).unwrap(), Rule { days: 0, gb: 0 }, "{odd}");
        }
        assert!(Rule::default().is_known() && !Rule { days: 5, gb: 0 }.is_known() && !Rule { days: 30, gb: 1 }.is_known());
    }

    #[test]
    fn a_stricter_choice_is_a_shorter_time_or_a_smaller_size() {
        let r = |days, gb| Rule { days, gb };
        for (new, old) in [(r(7, 0), r(30, 0)), (r(333, 0), r(0, 0)), (r(30, 256), r(30, 0)), (r(0, 4), r(30, 16))] {
            assert!(new.stricter_than(&old), "{new:?} {old:?}");
        }
        for (new, old) in [(r(30, 0), r(30, 0)), (r(0, 0), r(1, 4)), (r(60, 0), r(30, 0)), (r(30, 32), r(30, 16))] {
            assert!(!new.stricter_than(&old), "{new:?} {old:?}");
        }
    }

    #[test]
    fn only_a_file_right_in_the_bins_folder_is_in_the_bin() {
        let root = Path::new("space");
        assert_eq!(in_trash(root, ".trash/лист.txt"), Some(root.join(".trash").join("лист.txt")));
        assert_eq!(in_trash(root, ".trash\\лист.txt"), Some(root.join(".trash").join("лист.txt")));
        for rel in [
            "лист.txt", ".trash", ".trash/", ".trash/..", ".trash/.", ".trash/../лист.txt", ".trash/а/лист.txt", ".trash//лист.txt",
            "а/.trash/лист.txt", "/.trash/лист.txt", ".trashed/лист.txt", ".Trash/лист.txt", "",
        ] {
            assert_eq!(in_trash(root, rel), None, "{rel}");
        }
    }

    /// Files of the bin as a look finds them: name, size in GB, when he deleted it (seconds before `now`).
    fn bin(now: i64, files: &[(&str, i64, i64)]) -> Vec<(InBin, There)> {
        files
            .iter()
            .map(|(name, gb, ago)| {
                let put = chrono::DateTime::from_timestamp(now - ago, 0).unwrap().to_rfc3339();
                let at = vec![(PathBuf::from("space"), PathBuf::from("space/.trash").join(name))];
                let f = InBin { key: (*name).into(), file: Some((*name).into()), put, size: gb * GB, at };
                (f, There::Yes)
            })
            .collect()
    }

    fn goes(a: &mut Archive, now: i64, found: &[(InBin, There)], days: i64, gb: i64, just_now: bool) -> Vec<String> {
        let look = a.write(|con| note(con, now, found, Some(Rule { days, gb }), just_now)).unwrap();
        look.due.into_iter().map(|d| d.key).collect()
    }

    #[test]
    fn over_the_size_the_oldest_go_first_and_no_more_than_needed() {
        let (_d, mut a) = archive();
        let found = bin(T0, &[("б", 3, 5 * DAY), ("а", 2, 9 * DAY), ("в", 1, 2 * DAY), ("г", 2, 3600)]);
        // 8 GB lie there, all since before the rule: the first deleted goes first
        assert_eq!(goes(&mut a, T0, &found, 0, 16, false), Vec::<String>::new());
        assert_eq!(goes(&mut a, T0, &found, 0, 4, false), ["а", "б"]);
        // no limit
        assert_eq!(goes(&mut a, T0, &found, 0, 0, false), Vec::<String>::new());
        // one file larger than the limit goes too
        let one = bin(T0, &[("д", 5, DAY)]);
        assert_eq!(goes(&mut a, T0, &one, 0, 4, false), ["д"]);
    }

    #[test]
    fn a_file_deleted_a_minute_ago_waits_with_its_size() {
        let (_d, mut a) = archive();
        let found = bin(T0, &[("старий", 1, DAY), ("новий", 6, 60)]);
        assert_eq!(goes(&mut a, T0, &found, 0, 4, false), ["старий"]);
        // when he is asked about the choice, it is counted: it goes in a few minutes
        assert_eq!(goes(&mut a, T0, &found, 0, 4, true), ["старий", "новий"]);
        assert_eq!(goes(&mut a, T0 + JUST_NOW, &found, 0, 4, false), ["старий", "новий"]);
    }

    #[test]
    fn either_rule_is_enough_and_what_goes_by_time_makes_room() {
        let (_d, mut a) = archive();
        let old = bin(T0, &[("а", 3, 0)]);
        goes(&mut a, T0, &old, 30, 0, false);
        for d in 1..=20 {
            goes(&mut a, T0 + d * DAY, &old, 30, 0, false);
        }
        let now = T0 + 30 * DAY;
        for d in 21..30 {
            goes(&mut a, T0 + d * DAY, &old, 30, 0, false);
        }
        let mut found = bin(T0, &[("а", 3, 0)]);
        found.extend(bin(now, &[("б", 3, 3 * DAY), ("в", 1, 2 * DAY)]));
        // «а» has been there for 30 days; without it 4 GB are left, and that is not over the limit
        assert_eq!(goes(&mut a, now, &found, 30, 4, false), ["а"]);
        // by size alone, when time never erases
        assert_eq!(goes(&mut a, now, &found, 0, 4, false), ["а"]);
        found.extend(bin(now, &[("г", 1, DAY)]));
        assert_eq!(goes(&mut a, now, &found, 30, 4, false), ["а", "б"]);
    }

    #[test]
    fn while_the_files_of_the_archive_are_being_moved_nothing_goes() {
        let (_d, mut a) = archive();
        let found = bin(T0, &[("а", 9, 40 * DAY)]);
        a.write(|con| set_meta(con, "to_root_plan", "[]")).unwrap();
        assert_eq!(goes(&mut a, T0, &found, 0, 4, false), Vec::<String>::new());
        a.write(|con| Ok(con.execute("DELETE FROM meta WHERE key='to_root_plan'", [])?)).unwrap();
        assert_eq!(goes(&mut a, T0, &found, 0, 4, false), ["а"]);
    }
}
