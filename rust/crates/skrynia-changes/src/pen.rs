//! Writing entries: every line goes into the database in the transaction of the change it is about, and
//! into the picture at once ([`crate::state`]). [`crate::book`] puts the lines into the files later.

use indexmap::IndexMap;
use rusqlite::{params, Connection, OptionalExtension};
use skrynia_store::{dumps, now, Result};

use crate::line::{lane_of, seen_of, Entry, Fields, Seen, What, LANES};
use crate::state::State;

/// The most things one entry names.
const TOGETHER: usize = 500;

/// One change to write down.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Set(&'static str, String, Fields),
    Del(&'static str, String),
}

struct Lane {
    n: i64,
    x: String,
    /// What this lane has said it had seen.
    seen: Seen,
    /// The others' journals as read now.
    read: Seen,
    grew: bool,
}

pub struct Pen<'c> {
    pub st: State<'c>,
    /// This device's short id in the space.
    pub me: String,
    /// Who makes the changes; `None`: nobody in Скриня.
    pub by: Option<String>,
    /// Скриня makes all of them by itself.
    pub auto: bool,
    user: Option<String>,
    c: i64,
    lanes: Vec<Lane>,
    t: String,
    /// How many entries were written.
    pub written: usize,
    /// Only finding out what there is to write, on a reading connection.
    pub only_look: bool,
}

impl<'c> Pen<'c> {
    /// Ready to write; `None` when the journal is not kept in this database.
    pub fn new(con: &'c Connection) -> Result<Option<Pen<'c>>> {
        let st = State::new(con);
        let Some(writer) = st.meta("writer")? else { return Ok(None) };
        let me = crate::line::short(&writer).to_owned();
        let mut lanes = Vec::new();
        for lane in LANES {
            let row: Option<(i64, String, String)> = con
                .prepare_cached("SELECT n,x,seen FROM log_lanes WHERE w=? AND lane=?")?
                .query_row([&me as &str, lane], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?;
            let (n, x, seen) = row.unwrap_or((0, writer.clone(), "{}".into()));
            lanes.push(Lane {
                n,
                x,
                seen: seen_of(&serde_json::from_str(&seen)?),
                read: st.read_so_far(&me, lane)?,
                grew: false,
            });
        }
        let c = st.meta("c")?.and_then(|c| c.parse().ok()).unwrap_or(0);
        let user = st.meta("user")?;
        Ok(Some(Pen { st, me, by: user.clone(), auto: false, user, c, lanes, t: now(), written: 0, only_look: false }))
    }

    /// Write changes, those that say the same of several things as one entry.
    pub fn write(&mut self, ops: Vec<Op>) -> Result<()> {
        self.write_as(ops, false)
    }

    /// [`Pen::write`]; `auto`: Скриня does it itself to join two journals.
    pub fn write_as(&mut self, ops: Vec<Op>, auto: bool) -> Result<()> {
        let mut same: IndexMap<(&'static str, Option<String>), (Option<Fields>, Vec<String>)> = IndexMap::new();
        for op in ops {
            match op {
                Op::Set(_, _, f) if f.is_empty() => {}
                Op::Set(kind, id, f) => {
                    let key = (kind, Some(dumps(&serde_json::Value::Object(f.clone()))));
                    same.entry(key).or_insert_with(|| (Some(f), Vec::new())).1.push(id);
                }
                Op::Del(kind, id) => {
                    same.entry((kind, None)).or_insert_with(|| (None, Vec::new())).1.push(id);
                }
            }
        }
        for ((kind, _), (fields, ids)) in same {
            for ids in ids.chunks(TOGETHER) {
                let what = fields.clone().map_or(What::Del, What::Set);
                self.entry(kind, ids.to_vec(), what, auto)?;
            }
        }
        self.save()
    }

    fn entry(&mut self, kind: &'static str, ids: Vec<String>, what: What, auto: bool) -> Result<()> {
        let name = lane_of(kind);
        let i = LANES.iter().position(|l| *l == name).expect("a part of the journal");
        self.c += 1;
        let lane = &mut self.lanes[i];
        let news: Seen = lane
            .read
            .iter()
            .filter(|(w, n)| lane.seen.get(*w).copied().unwrap_or(0) < **n)
            .map(|(w, n)| (w.clone(), *n))
            .collect();
        lane.seen.extend(news.clone());
        lane.n += 1;
        lane.grew = true;
        // his words that went along with a file changed outside Скриня are still his; Скриня carried them
        let carried = self.by.is_none() && matches!(kind, "label" | "mark" | "fact" | "answer" | "adopted" | "link");
        let e = Entry {
            n: lane.n,
            c: self.c,
            t: self.t.clone(),
            by: if carried { self.user.clone() } else { self.by.clone() },
            auto: auto || self.auto || carried,
            seen: news,
            on: kind.to_owned(),
            ids,
            what,
        };
        let (line, x) = e.line(&lane.x);
        lane.x = x;
        self.st
            .con
            .prepare_cached("INSERT INTO log_own(lane,n,line) VALUES(?,?,?)")?
            .execute(params![name, e.n, line])?;
        let seen = lane.seen.clone();
        self.st.take(&self.me, &e, &seen)?;
        for id in &e.ids {
            self.st.here(kind, id, matches!(e.what, What::Set(_)))?;
        }
        self.written += 1;
        Ok(())
    }

    fn save(&mut self) -> Result<()> {
        let mut any = false;
        for (name, lane) in LANES.iter().zip(&mut self.lanes) {
            if !std::mem::take(&mut lane.grew) {
                continue;
            }
            any = true;
            self.st
                .con
                .prepare_cached(
                    "INSERT INTO log_lanes(w,lane,n,x,seen) VALUES(?,?,?,?,?) ON CONFLICT(w,lane)
                     DO UPDATE SET n=excluded.n, x=excluded.x, seen=excluded.seen",
                )?
                .execute(params![self.me, name, lane.n, lane.x, serde_json::to_string(&lane.seen)?])?;
        }
        if any {
            self.st.set_meta("c", &self.c.to_string())?;
        }
        Ok(())
    }
}
