//! The journal of every change in a space (docs/journal.md): what changed in its files and in what the user
//! entered, by whom and on which device.
//!
//! - [`capture`]: notices every change of a transaction and writes it down with it;
//! - [`book`]: the journal's files in the space, this device's own and those of others;
//! - [`state`]: what all journals say, put together;
//! - [`apply`]: from the journal into the database;
//! - [`look`]: changes made in the folder outside Скриня;
//! - [`notes`]: the small files of the service folder (label notes, slices, answers to stories);
//! - [`restore`]: a database made again from the journals.
//!
//! [`Changes`] is what the program keeps open for a space. Its steps run on a thread of their own; every write
//! is a short job of the store's writer, so the user's actions go first and the window waits for nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;
use skrynia_home::Home;
use skrynia_store::{answers, Archive, Priority, Result, Writer};

pub mod apply;
pub mod book;
pub mod capture;
pub mod items;
pub mod line;
pub mod look;
pub mod notes;
pub mod pen;
pub mod read;
pub mod restore;
pub mod state;

use apply::Work;
use book::{End, Own, Stands};
use line::{seen_of, short, Entry, Seen, What, LANES};
use pen::{Op, Pen};
use state::State;

pub(crate) fn ids_of(con: &Connection, sql: &str) -> Result<BTreeSet<String>> {
    Ok(con.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// The journal of one open space.
pub struct Changes {
    space: PathBuf,
    own: Mutex<Option<Own>>,
    /// Something could not be written down: the next step looks through everything.
    failed: Arc<AtomicBool>,
    pub(crate) looked: Mutex<look::Seen>,
}

/// Make the journal's tables ready for a space on this device.
pub(crate) fn prepare(con: &Connection, space: &Path, user: &str) -> Result<()> {
    skrynia_import::places::ensure(con)?;
    con.execute_batch(state::TABLES)?;
    let st = State::new(con);
    st.set_meta("space", &space.to_string_lossy())?;
    if st.meta("writer")?.is_none() {
        let taken: BTreeSet<String> = book::all(space).iter().map(|o| short(&o.writer).to_owned()).collect();
        let mut id = uuid::Uuid::new_v4().to_string();
        while taken.contains(short(&id)) {
            id = uuid::Uuid::new_v4().to_string();
        }
        st.set_meta("writer", &id)?;
        st.set_meta("user", user)?;
    }
    remember_all(&st)
}

/// Before schema 11 a long list of answers forgot its oldest ones, though the journal has them all. They are put
/// back once, before those he gave later: a missing answer now always means that he took it back.
fn remember_all(st: &State) -> Result<()> {
    /// How many answers each list held.
    const HELD: [(&str, usize); 5] = [
        (answers::DISTINCT, 2000),
        (answers::NOT_EVENTS, 500),
        (answers::KEEP_ALL, 2000),
        (answers::PAIRS, 5000),
        (answers::COPY_EXAMPLES, skrynia_import::dupmodel::MAX_EXAMPLES),
    ];
    if st.meta("answers whole")?.is_some() {
        return Ok(());
    }
    for (key, held) in HELD {
        let now = answers::all(st.con, key)?;
        if now.len() < held {
            continue;
        }
        let mut all: Vec<(String, serde_json::Value)> = Vec::new();
        if key == answers::COPY_EXAMPLES {
            for i in st.ids("example")? {
                if let Some(t) = st.thing("example", &i)?.filter(|t| t.alive(&Seen::new())) {
                    all.extend(apply::example_row(&t.fields()));
                }
            }
        } else {
            for (id, v, _) in capture::answers_said(st, key, answers::shape(key).unwrap_or(answers::Shape::List))? {
                all.push((id[key.len() + 1..].to_owned(), v));
            }
        }
        let there: BTreeSet<String> = now.into_iter().map(|a| a.0).collect();
        all.retain(|a| !there.contains(&a.0));
        // the oldest first, as the lists are read
        st.con.execute_batch(
            "CREATE TEMP TABLE later AS SELECT what,about,value,at FROM main.user_answers WHERE false;",
        )?;
        st.con.execute("INSERT INTO temp.later SELECT what,about,value,at FROM main.user_answers WHERE what=? ORDER BY rowid", [key])?;
        st.con.execute("DELETE FROM main.user_answers WHERE what=?", [key])?;
        for (about, v) in all {
            st.con.execute(
                "INSERT INTO main.user_answers(what,about,value) VALUES(?,?,?)",
                params![key, about, v.to_string()],
            )?;
        }
        st.con.execute_batch(
            "INSERT INTO main.user_answers(what,about,value,at) SELECT what,about,value,at FROM temp.later ORDER BY rowid;
             DROP TABLE temp.later;",
        )?;
    }
    st.set_meta("answers whole", "1")
}

/// Who this device's user is in a space: the one its journals are of (a private space is one person's), else
/// this device's own user.
pub fn user_of(space: &Path, home: &Home) -> std::result::Result<String, String> {
    match book::all(space).into_iter().map(|o| o.user).find(|u| !u.is_empty()) {
        Some(u) => {
            home.know_user(&u)?;
            Ok(u)
        }
        None => home.user(),
    }
}

/// The journals of a space, for [`skrynia_home::settle_with`].
pub struct Journals<'a>(pub &'a Home);

impl skrynia_home::Journals for Journals<'_> {
    fn whole(&self, space: &Path) -> Option<bool> {
        (!book::all(space).is_empty()).then(|| is_whole(space))
    }

    fn restore(&self, space: &Path, db: &Path) -> std::result::Result<(), String> {
        restore::from_journals(space, db, self.0)
    }
}

/// Whether some journal in the space was written whole, so that a database can be made from it.
pub fn is_whole(space: &Path) -> bool {
    book::all(space).iter().any(|o| {
        let mut whole = false;
        let r = book::read(&o.folder, line::OWN, &End::default(), &mut |e, _, _| {
            whole |= e.on == "journal" && matches!(&e.what, What::Set(f) if f.get("whole") == Some(&json!(true)));
            Ok(())
        });
        r.is_ok() && whole
    })
}

impl Changes {
    /// Begin to keep the journal: from here on every write of `writer` is written down with it.
    pub fn start(writer: &Writer, space: &Path, home: &Home) -> std::result::Result<Changes, String> {
        let user = user_of(space, home)?;
        let folder = space.to_path_buf();
        writer
            .submit_quietly(Priority::User, move |con| {
                prepare(con, &folder, &user)?;
                capture::touch(con)
            })
            .wait()
            .map_err(|e| e.to_string())?;
        let failed = Arc::new(AtomicBool::new(false));
        writer.before_commit(capture::before_commit(Arc::clone(&failed)));
        Ok(Changes {
            space: space.to_path_buf(),
            own: Mutex::new(None),
            failed,
            looked: Mutex::new(look::Seen::default()),
        })
    }

    pub fn space(&self) -> &Path {
        &self.space
    }

    fn meta(&self, con: &Connection, key: &str) -> Result<Option<String>> {
        State::new(con).meta(key)
    }

    /// Whether everything of this space was written down once and read back from the files as it is: the
    /// journal then stands for the copy of the labels that was kept before it.
    pub fn proven(&self, con: &Connection) -> bool {
        self.meta(con, "proven").ok().flatten().is_some()
    }

    // ------------------------------------------------------------ everything written down

    /// Look through everything and write down what the journal does not say: the whole archive the first
    /// time, later what was changed without the journal (the command line, an older version). `go` is asked
    /// whether to go on; stopping at any point leaves the rest for the next time. Answers whether nothing
    /// is left.
    pub fn check(&self, writer: &Writer, go: &mut dyn FnMut() -> bool) -> Result<bool> {
        let reader = Archive::reader(writer.path())?;
        let mut before = usize::MAX;
        loop {
            let Some(left) = capture::unwritten(&reader, go)? else { return Ok(false) };
            if left.is_empty() {
                break;
            }
            // what cannot be written stays the same however often it is tried
            if left.len() >= before {
                eprintln!("журнал змін: не записано {}, як-от {:?}", left.len(), &left[..left.len().min(3)]);
                return Ok(false);
            }
            before = left.len();
            for some in left.chunks(200) {
                if !go() {
                    return Ok(false);
                }
                let some = some.to_vec();
                writer
                    .submit_quietly(Priority::Background, move |con| {
                        for (kind, id) in &some {
                            capture::note(con, kind, id)?;
                        }
                        Ok(())
                    })
                    .wait()?;
            }
        }
        notes::check(self, writer)?;
        if !go() {
            return Ok(false);
        }
        writer
            .submit_quietly(Priority::Background, |con| {
                let Some(mut pen) = Pen::new(con)? else { return Ok(()) };
                let me = pen.me.clone();
                if pen.st.thing("journal", &me)?.is_none() {
                    let whole = [("whole".to_owned(), json!(true))].into_iter().collect();
                    pen.write(vec![Op::Set("journal", me, whole)])?;
                }
                Ok(())
            })
            .wait()?;
        self.failed.store(false, Ordering::SeqCst);
        Ok(true)
    }

    /// Whether something could not be written down since the last [`Changes::check`].
    pub fn needs_check(&self) -> bool {
        self.failed.load(Ordering::SeqCst)
    }

    // ------------------------------------------------------------ this device's files

    /// Put what was written down into this device's files.
    pub fn push(&self, writer: &Writer) -> Result<usize> {
        let mut own = self.own.lock().unwrap_or_else(|e| e.into_inner());
        if own.as_ref().is_none_or(|o| !o.untouched()) {
            *own = self.open_own(writer)?;
        }
        let reader = Archive::reader(writer.path())?;
        match own.as_mut() {
            Some(o) => o.push(&reader),
            None => Ok(0),
        }
    }

    fn open_own(&self, writer: &Writer) -> Result<Option<Own>> {
        let reader = Archive::reader(writer.path())?;
        let Some((own, stands)) = Own::open(&self.space, &reader)? else { return Ok(None) };
        match stands {
            Stands::Behind => return Ok(Some(own)),
            Stands::Ahead => {
                let folder = own.folder().to_path_buf();
                writer.submit(Priority::Background, move |con| read_back(con, &folder)).wait()?;
            }
            Stands::Apart(common) => {
                let space = self.space.clone();
                writer.submit(Priority::Background, move |con| apart(con, &space, &common)).wait()?;
            }
        }
        Ok(Own::open(&self.space, &reader)?.map(|o| o.0))
    }

    // ------------------------------------------------------------ the others' journals

    /// Read what the other devices' journals in the space have new. Only once everything of this device is
    /// written down ([`Changes::check`]). Answers whether something was new.
    pub fn others(&self, writer: &Writer, go: &mut dyn FnMut() -> bool) -> Result<bool> {
        let reader = Archive::reader(writer.path())?;
        let st = State::new(&reader);
        let Some(me) = st.meta("writer")? else { return Ok(false) };
        let mut any = false;
        for o in book::all(&self.space) {
            if o.writer == me {
                continue;
            }
            for lane in LANES {
                let from = lane_end(&reader, short(&o.writer), lane)?;
                if !has_more(&o.folder, lane, &from) {
                    continue;
                }
                let take = |from: &End| -> Result<bool> {
                    let mut some: Vec<Entry> = Vec::new();
                    let mut news = false;
                    let send = |some: &mut Vec<Entry>, end: &End| -> Result<()> {
                        let (some, end, o) = (std::mem::take(some), end.clone(), o.clone());
                        writer
                            .submit(Priority::Background, move |con| {
                                capture::note(con, "quiet", "")?;
                                let mut touched = BTreeMap::new();
                                take_in(con, &o, lane, &some, &end, &mut touched)?;
                                let Some(mut pen) = Pen::new(con)? else { return Ok(()) };
                                let mut w = Work::default();
                                apply::things(&mut pen, &mut w, &touched)?;
                                notes::to_disk(&pen, &touched)?;
                                apply::finish(con, &w)
                            })
                            .wait()
                    };
                    let (end, _) = book::read(&o.folder, lane, from, &mut |e, _, end| {
                        some.push(e);
                        news = true;
                        if some.len() >= 1000 {
                            send(&mut some, end)?;
                        }
                        Ok(())
                    })?;
                    if !some.is_empty() {
                        send(&mut some, &end)?;
                    }
                    Ok(news)
                };
                let mut news = take(&from)?;
                if !news && from.n > 0 {
                    // its parts were written again another way: read from the start, known entries change nothing
                    news = take(&End::default())?;
                }
                any |= news;
                if !go() {
                    return Ok(any);
                }
            }
        }
        if any {
            self.settle_down(writer, go)?;
            self.looked.lock().unwrap_or_else(|e| e.into_inner()).soon();
        }
        Ok(any)
    }

    /// After reading others: whatever of the labels and answers still differs from the journal is brought to it.
    /// Everything of this device was written down before, so the journal is right. (Labels that went into
    /// each other on several devices at once leave such rests.)
    fn settle_down(&self, writer: &Writer, go: &mut dyn FnMut() -> bool) -> Result<()> {
        for _ in 0..3 {
            let Some(left) = capture::unwritten(&Archive::reader(writer.path())?, go)? else { return Ok(()) };
            let mut touched: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for (kind, id) in left {
                let id = if kind == "answer" { format!("{id}/") } else { id };
                if matches!(kind.as_str(), "label" | "mark" | "link" | "adopted" | "answer") {
                    touched.entry(kind).or_default().insert(id);
                }
            }
            if touched.is_empty() {
                return Ok(());
            }
            let failed = Arc::clone(&self.failed);
            writer
                .submit(Priority::Background, move |con| {
                    // something of his is not in the journal yet: the next check writes it down first
                    if failed.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    capture::note(con, "quiet", "")?;
                    let Some(mut pen) = Pen::new(con)? else { return Ok(()) };
                    let mut w = Work::default();
                    apply::things(&mut pen, &mut w, &touched)?;
                    apply::finish(con, &w)
                })
                .wait()?;
        }
        Ok(())
    }

    // ------------------------------------------------------------ the proof

    /// Read every journal back from the files alone and compare the picture with the one in the database.
    /// `None`: something changed meanwhile, or not everything is in the files yet; ask again later.
    pub fn prove(&self, writer: &Writer) -> Result<Option<bool>> {
        let reader = Archive::reader(writer.path())?;
        let scratch = writer.path().with_extension("proof.part");
        let _ = std::fs::remove_file(&scratch);
        let r = (|| -> Result<Option<bool>> {
            let con = Connection::open(&scratch)?;
            con.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; BEGIN")?;
            con.execute_batch(state::TABLES)?;
            read_all(&con, &self.space)?;
            con.execute_batch("COMMIT")?;
            let ends = |c: &Connection| -> Result<Vec<(String, String, i64)>> {
                Ok(c.prepare("SELECT w,lane,n FROM log_lanes WHERE n>0 ORDER BY 1,2")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<rusqlite::Result<_>>()?)
            };
            // one moment of the database, whatever is written meanwhile
            reader.execute_batch("BEGIN")?;
            if ends(&reader)? != ends(&con)? {
                return Ok(None);
            }
            let sql = "SELECT kind,id,data FROM log_state ORDER BY kind,id";
            let (mut a, mut b) = (reader.prepare(sql)?, con.prepare(sql)?);
            let (mut a, mut b) = (a.query([])?, b.query([])?);
            loop {
                let row = |r: Option<&rusqlite::Row>| -> Result<Option<(String, String, String)>> {
                    Ok(match r {
                        Some(r) => Some((r.get(0)?, r.get(1)?, r.get(2)?)),
                        None => None,
                    })
                };
                match (row(a.next()?)?, row(b.next()?)?) {
                    (None, None) => return Ok(Some(true)),
                    (x, y) if x == y => {}
                    (x, y) => {
                        eprintln!("журнал змін: у базі {x:?}, у файлах {y:?}");
                        return Ok(Some(false));
                    }
                }
            }
        })();
        let _ = std::fs::remove_file(&scratch);
        if r.as_ref().is_ok_and(|r| *r == Some(true)) {
            writer
                .submit_quietly(Priority::Background, |con| State::new(con).set_meta("proven", &skrynia_store::now()))
                .wait()?;
        }
        r
    }
}

/// How far a lane of a journal is read.
pub(crate) fn lane_end(con: &Connection, w: &str, lane: &str) -> Result<End> {
    Ok(con
        .query_row("SELECT n,x,part,at FROM log_lanes WHERE w=? AND lane=?", [w, lane], |r| {
            Ok(End { n: r.get(0)?, x: r.get(1)?, part: r.get(2)?, at: r.get::<_, i64>(3)? as u64 })
        })
        .optional()?
        .unwrap_or_default())
}

/// Whether a lane's files hold anything past `from`.
fn has_more(folder: &Path, lane: &str, from: &End) -> bool {
    let part = |n: i64| std::fs::metadata(folder.join(lane).join(format!("{n:06}.jsonl"))).map(|m| m.len()).ok();
    if from.part == 0 {
        return part(1).is_some();
    }
    part(from.part).is_some_and(|len| len != from.at) || part(from.part + 1).is_some()
}

/// Put entries of one lane of a journal into the picture. Those read before change nothing.
pub(crate) fn take_in(
    con: &Connection,
    o: &book::Other,
    lane: &str,
    entries: &[Entry],
    end: &End,
    touched: &mut BTreeMap<String, BTreeSet<String>>,
) -> Result<()> {
    let st = State::new(con);
    let w = short(&o.writer);
    let row: Option<(i64, String)> = con
        .prepare_cached("SELECT n,seen FROM log_lanes WHERE w=? AND lane=?")?
        .query_row([w, lane], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let (known, seen) = row.unwrap_or((0, "{}".into()));
    let mut seen: Seen = seen_of(&serde_json::from_str(&seen)?);
    let mut c: i64 = st.meta("c")?.and_then(|c| c.parse().ok()).unwrap_or(0);
    let is_archive = con.prepare_cached("SELECT 1 FROM sqlite_master WHERE name='decisions'")?.exists([])?;
    for e in entries.iter().filter(|e| e.n > known) {
        seen.extend(e.seen.clone());
        c = c.max(e.c);
        if is_archive {
            apply::rows(con, e)?;
        }
        let left = st.take(w, e, &seen)?;
        if !left.is_empty() {
            touched.entry("left".to_owned()).or_default().extend(left);
        }
        let t = touched.entry(e.on.clone()).or_default();
        t.extend(e.ids.iter().cloned());
    }
    st.set_meta("c", &c.to_string())?;
    con.prepare_cached(
        "INSERT INTO log_lanes(w,lane,n,x,seen,part,at,writer,user,name) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
         ON CONFLICT(w,lane) DO UPDATE SET n=max(n,?3),x=CASE WHEN ?3>=n THEN ?4 ELSE x END,seen=?5,
         part=CASE WHEN ?3>=n THEN ?6 ELSE part END,at=CASE WHEN ?3>=n THEN ?7 ELSE at END,writer=?8,user=?9,name=?10",
    )?
    .execute(params![
        w,
        lane,
        end.n,
        end.x,
        serde_json::to_string(&seen)?,
        end.part,
        end.at as i64,
        o.writer,
        o.user,
        o.name
    ])?;
    Ok(())
}

/// Read every journal of a space into the picture of `con`, from the start. What the entries touched comes back.
pub(crate) fn read_all(con: &Connection, space: &Path) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let mut touched = BTreeMap::new();
    for o in book::all(space) {
        for lane in LANES {
            let mut some = Vec::new();
            let (end, _) = book::read(&o.folder, lane, &End::default(), &mut |e, _, end| {
                some.push(e);
                if some.len() >= 5000 {
                    take_in(con, &o, lane, &std::mem::take(&mut some), end, &mut touched)?;
                }
                Ok(())
            })?;
            take_in(con, &o, lane, &some, &end, &mut touched)?;
        }
    }
    Ok(touched)
}

/// This device's data came from a backup and its journal's files go on past it: take the rest in.
fn read_back(con: &Connection, folder: &Path) -> Result<()> {
    capture::note(con, "quiet", "")?;
    let st = State::new(con);
    let me = st.meta("writer")?.unwrap_or_default();
    let mut touched: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let o = book::Other {
        folder: folder.to_path_buf(),
        writer: me.clone(),
        user: st.meta("user")?.unwrap_or_default(),
        name: String::new(),
    };
    for lane in LANES {
        let known: i64 = con.query_row("SELECT coalesce(max(n),0) FROM log_own WHERE lane=?", [lane], |r| r.get(0))?;
        let mut some = Vec::new();
        let (end, _) = book::read(folder, lane, &End::default(), &mut |e, line, _| {
            if e.n > known {
                con.prepare_cached("INSERT INTO log_own(lane,n,line) VALUES(?,?,?)")?.execute(params![lane, e.n, line])?;
                some.push(e);
            }
            Ok(())
        })?;
        if !some.is_empty() {
            take_in(con, &o, lane, &some, &End { part: 0, at: 0, ..end }, &mut touched)?;
        }
    }
    let Some(mut pen) = Pen::new(con)? else { return Ok(()) };
    let mut w = Work::default();
    apply::things(&mut pen, &mut w, &touched)?;
    apply::finish(con, &w)
}

/// Two computers went on with one journal (the disk was copied): this one goes on under a new id. What only
/// it has is written again under that id, over everything the files say.
fn apart(con: &Connection, space: &Path, common: &[i64]) -> Result<()> {
    capture::note(con, "quiet", "")?;
    let st = State::new(con);
    let old = st.meta("writer")?.unwrap_or_default();
    let mut mine: Vec<Entry> = Vec::new();
    for (lane, common) in LANES.iter().zip(common) {
        let lines: Vec<String> = con
            .prepare("SELECT line FROM log_own WHERE lane=? AND n>? ORDER BY n")?
            .query_map(params![lane, common], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut before: String = if *common == 0 {
            old.clone()
        } else {
            let line: String =
                con.query_row("SELECT line FROM log_own WHERE lane=? AND n=?", params![lane, common], |r| r.get(0))?;
            line[line.len() - 18..line.len() - 2].to_owned()
        };
        for l in lines {
            let Some((e, x)) = Entry::read(&before, &l) else { break };
            before = x;
            mine.push(e);
        }
    }
    mine.sort_by_key(|e| e.c);
    con.execute_batch(
        "DELETE FROM log_state; DELETE FROM log_into; DELETE FROM log_lanes; DELETE FROM log_own;
         DELETE FROM log_meta WHERE key IN ('writer','c','proven');",
    )?;
    let user = st.meta("user")?.unwrap_or_default();
    prepare(con, space, &user)?;
    read_all(con, space)?;
    let Some(mut pen) = Pen::new(con)? else { return Ok(()) };
    for e in mine {
        let ops = e
            .ids
            .iter()
            .map(|id| match &e.what {
                What::Set(f) => Op::Set(known_kind(&e.on), id.clone(), f.clone()),
                What::Del => Op::Del(known_kind(&e.on), id.clone()),
            })
            .collect();
        pen.by = e.by.clone();
        pen.write(ops)?;
    }
    let mut w = Work::default();
    let touched = everything(&pen.st)?;
    apply::things(&mut pen, &mut w, &touched)?;
    apply::finish(con, &w)
}

/// The kinds this version writes, by name.
const KINDS: [&str; 15] = [
    "item", "space", "label", "mark", "link", "fact", "origin", "batch", "answer", "adopted", "decision", "act", "doc",
    "example",
    "journal",
];

fn known_kind(kind: &str) -> &'static str {
    KINDS.iter().find(|k| **k == kind).copied().unwrap_or("journal")
}

/// Every thing of the picture.
pub(crate) fn everything(st: &State) -> Result<BTreeMap<String, BTreeSet<String>>> {
    KINDS
        .iter()
        .filter(|k| !matches!(**k, "decision" | "act" | "journal"))
        .map(|k| Ok(((*k).to_owned(), st.ids(k)?)))
        .collect()
}
