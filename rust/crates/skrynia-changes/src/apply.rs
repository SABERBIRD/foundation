//! From the journal into the database: what another device wrote, or everything when the database is made
//! again (docs/journal.md, sections 5 and 6).
//!
//! Only what people said is written here; what the archive works out from it is worked out again over it
//! ([`finish`] queues that). The user's folder is not touched. A thing about a file that is not here waits in
//! the picture and is written when the file comes ([`arrived`]).

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::types::Value as Sql;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_labels::{is_service_role, name_key, SENSITIVE, UNCERTAIN};
use skrynia_store::answers::{COPY_EXAMPLES, KEYS, NOT_PROJECTS};
use skrynia_store::{answers, dumps, queue, said, Result};

use crate::capture::answers_said;
use crate::line::{hash, Entry, Fields, Seen, What};
use crate::pen::{Op, Pen};
use crate::read;
use crate::state::halves;

/// What he said with a label on files, each table with its columns but the label. The faces hang on his statement.
const HIS_ROWS: [(&str, &str); 3] = [
    ("user_labels", "file_id,user_id,yes,how,at,said"),
    ("user_carried", "file_id,user_id,who,yes,how,confidence,said,at"),
    ("user_faces", "file_id,user_id,face,at"),
];

/// What the changes touch that is worked out again afterwards.
#[derive(Debug, Default)]
pub struct Work {
    pub files: BTreeSet<String>,
    pub labels: BTreeSet<String>,
    /// Files whose reading takes his words into account (a date, «Чутливе»).
    pub read_again: BTreeSet<String>,
    /// Something is said of the places of files: the next look at the folder settles it.
    pub look: bool,
    done: BTreeSet<String>,
}

/// Queue what is worked out over his words: the suggestions of the labels, the events, the search.
pub fn finish(con: &Connection, w: &Work) -> Result<()> {
    for f in &w.files {
        skrynia_store::upgrade::reindex_labels(con, f)?;
    }
    for l in &w.labels {
        if read::exists(con, "labels", l)? {
            queue::enqueue(con, "recheck", "", Some(l), 90)?;
        }
    }
    for f in &w.read_again {
        queue::enqueue(con, "parse", f, None, 10)?;
    }
    if !w.files.is_empty() || !w.read_again.is_empty() {
        queue::enqueue(con, "regroup", "", None, 40)?;
    }
    Ok(())
}

/// Put the rows of append-only tables an entry carries into them, once, whoever wrote them.
pub fn rows(con: &Connection, e: &Entry) -> Result<()> {
    let Some((kind, table, columns)) = read::ROWS.iter().find(|r| r.0 == e.on) else { return Ok(()) };
    let What::Set(set) = &e.what else { return Ok(()) };
    let Some(row) = set.get("row").and_then(Value::as_object) else { return Ok(()) };
    let values: Vec<rusqlite::types::Value> = columns
        .iter()
        .map(|c| match row.get(*c) {
            None | Some(Value::Null) => rusqlite::types::Value::Null,
            Some(Value::Number(n)) => n
                .as_i64()
                .map(rusqlite::types::Value::Integer)
                .unwrap_or_else(|| rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0))),
            Some(v) => rusqlite::types::Value::Text(read::column_text(Some(v), "")),
        })
        .collect();
    for id in &e.ids {
        let here: Option<i64> = con
            .prepare_cached("SELECT here FROM log_rows WHERE kind=? AND id=? ORDER BY here LIMIT 1")?
            .query_row([kind, id.as_str()], |r| r.get(0))
            .optional()?;
        match here {
            Some(here) => {
                let sets = columns.iter().map(|c| format!("{c}=?")).collect::<Vec<_>>().join(",");
                let mut v = values.clone();
                v.push(here.into());
                con.prepare_cached(&format!("UPDATE {table} SET {sets} WHERE id=?"))?
                    .execute(rusqlite::params_from_iter(v))?;
            }
            None => {
                let marks = vec!["?"; columns.len()].join(",");
                con.prepare_cached(&format!("INSERT INTO {table}({}) VALUES({marks})", columns.join(",")))?
                    .execute(rusqlite::params_from_iter(values.clone()))?;
                con.prepare_cached("INSERT INTO log_rows(kind,here,id) VALUES(?,?,?)")?
                    .execute(params![kind, con.last_insert_rowid(), id])?;
            }
        }
    }
    Ok(())
}

/// Write things into the database as the journal says them now. Labels come first, then what is said of
/// files and with labels.
pub fn things(pen: &mut Pen, w: &mut Work, touched: &BTreeMap<String, BTreeSet<String>>) -> Result<()> {
    let none = BTreeSet::new();
    let of = |k: &str| touched.get(k).unwrap_or(&none);
    w.done.clear();
    let con = pen.st.con;
    let mut labels = of("label").clone();
    let (mut links, mut events) = (of("link").clone(), of("adopted").clone());
    // labels that went into one and now go into another, or into none: whatever the first got with them is
    // put together again
    for l in of("left") {
        let c = pen.st.canon(l)?;
        labels.extend(
            con.prepare_cached(
                "SELECT from_id FROM label_links WHERE to_id=?1 AND legacy=2 UNION SELECT id FROM labels WHERE context_parent=?1",
            )?
            .query_map([&c], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        );
        con.execute(
            "DELETE FROM label_links WHERE (from_id=?1 OR to_id=?1) AND legacy=0 AND source='user'",
            [&c],
        )?;
        links.extend(pen.st.ids("link")?);
        con.execute("DELETE FROM previously_adopted_events WHERE label_id=?", [&c])?;
        for own in pen.st.group(&c)? {
            events.extend(pen.st.under("adopted", &format!("{own}|"))?.into_iter().map(|t| t.0));
        }
        labels.insert(c);
    }
    for l in &labels {
        label(pen, w, l)?;
    }
    // his marks of a label that changed its place: a label brought back, or gone into another, has them again
    let mut marks: BTreeSet<String> = of("mark").clone();
    for l in &labels {
        let c = pen.st.canon(l)?;
        for own in pen.st.group(&c)? {
            for (id, t) in pen.st.under("mark", &format!("{own}|"))? {
                let f = halves(&id).1;
                if !marks.contains(&id)
                    && (!t.here || read::mark(pen.st.con, &c, f)? != pen.st.mark(&c, f)?.map(|m| m.0))
                {
                    marks.insert(id);
                }
            }
        }
        let covered: Vec<String> = pen
            .st
            .con
            .prepare_cached("SELECT file_id FROM user_labels WHERE label_id=?")?
            .query_map([&c], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if pen.st.thing("label", &c)?.is_some_and(|t| !t.x.is_empty()) {
            marks.extend(covered.into_iter().map(|f| format!("{c}|{f}")));
        }
    }
    // a merge taken back: the label that stayed gives away what it got
    for l in of("left") {
        let c = pen.st.canon(l)?;
        marks.extend(his_files(pen.st.con, &c)?.into_iter().map(|f| format!("{c}|{f}")));
    }
    for b in of("batch") {
        batch(pen, b)?;
    }
    for m in &marks {
        mark(pen, w, m)?;
    }
    for f in of("fact") {
        fact(pen, w, f)?;
    }
    for o in of("origin") {
        origin(pen, w, o)?;
    }
    for l in &links {
        link(pen, w, l)?;
    }
    for a in &events {
        adopted(pen, w, a)?;
    }
    let mut keys: BTreeSet<&str> = of("answer").iter().map(|a| read::key_of(a)).collect();
    if !labels.is_empty() {
        keys.extend(KEYS.iter().map(|a| a.0));
    }
    for k in keys {
        answers(pen, k)?;
    }
    examples(pen, of("example"))?;
    w.look |= !of("item").is_empty();
    Ok(())
}

/// A file is in the archive now: everything the journal says of it goes with it.
pub fn arrived(pen: &mut Pen, w: &mut Work, file: &str) -> Result<()> {
    let mut touched: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for kind in ["mark", "fact", "origin", "adopted"] {
        for (id, _) in pen.st.about(kind, file)? {
            touched.entry(kind.to_owned()).or_default().insert(id);
        }
    }
    if touched.is_empty() {
        return Ok(());
    }
    things(pen, w, &touched)
}

fn text(f: &Fields, k: &str) -> Option<String> {
    f.get(k).and_then(Value::as_str).map(str::to_owned)
}

// ---------------------------------------------------------------- labels

/// Bring a label to what the journal says; whether the database has it (or the one it went into) now.
fn label(pen: &mut Pen, w: &mut Work, id: &str) -> Result<bool> {
    let con = pen.st.con;
    let kept = pen.st.canon(id)?;
    if kept != id {
        let ok = label(pen, w, &kept)?;
        if read::exists(con, "labels", id)? {
            if ok {
                fold(pen, w, id, &kept)?;
                // what came with it here gives way to what the journal says
                w.done.remove(&kept);
                label(pen, w, &kept)?;
            } else {
                drop_label(con, w, id)?;
            }
        }
        pen.st.here("label", id, false)?;
        return Ok(ok);
    }
    // each label once in a pass: labels can name each other
    if !w.done.insert(id.to_owned()) {
        return read::exists(con, "labels", id);
    }
    let there = read::exists(con, "labels", id)?;
    let Some(t) = pen.st.thing("label", id)? else { return Ok(there) };
    if !pen.st.label_alive(id)? {
        if there {
            drop_label(con, w, id)?;
        }
        pen.st.here("label", id, false)?;
        return Ok(false);
    }
    let mut f = pen.st.label_fields(id, &t)?;
    f.shift_remove("into");
    for k in ["parent", "part_of"] {
        if let Some(p) = text(&f, k) {
            let mut kept = pen.st.canon(&p)?;
            let ok = kept != id && !closes_circle(pen, id, k)? && label(pen, w, &kept)?;
            // writing it can have joined it with another
            kept = pen.st.canon(&kept)?;
            if ok && kept != id {
                f.insert(k.into(), json!(kept));
            } else {
                f.shift_remove(k);
            }
        }
    }
    // naming one label can have joined this one with another
    let kept = pen.st.canon(id)?;
    if kept != id {
        w.done.remove(id);
        return label(pen, w, id);
    }
    // one that went into another by the journal gives its place up first
    while let Some(twin) = same_place(con, id, &f)? {
        if pen.st.canon(&twin)? == twin {
            break;
        }
        label(pen, w, &twin)?;
        if read::exists(con, "labels", &twin)? {
            break;
        }
    }
    let kept = pen.st.canon(id)?;
    if kept != id {
        w.done.remove(id);
        return label(pen, w, id);
    }
    if let Some(twin) = same_place(con, id, &f)? {
        let said = pen.st.thing("label", &twin)?;
        let his = said.is_some() && pen.st.label_alive(&twin)?;
        if !his {
            // the archive made the same label here by itself: it takes this one's id
            fold(pen, w, &twin, id)?;
        } else {
            let g = said.map(|t| t.fields()).unwrap_or_default();
            let older = |f: &Fields, i: &str| (text(f, "made").unwrap_or_default(), i.to_owned());
            let mine_first = older(&f, id) < older(&g, &twin);
            if f.contains_key("p.renamed") || g.contains_key("p.renamed") {
                // he gave one name to two labels on two devices: both stay, the later one is numbered,
                // and joining them is offered to him like any two labels
                let (loser, name) = if mine_first { (twin.clone(), text(&g, "name")) } else { (id.to_owned(), text(&f, "name")) };
                let name = free_name(con, &f, &name.unwrap_or_default())?;
                pen.write_as(
                    vec![Op::Set("label", loser.clone(), [("name".to_owned(), json!(name))].into_iter().collect())],
                    true,
                )?;
                if loser == id {
                    f.insert("name".into(), json!(name));
                } else {
                    if said::label_facts(con, &twin)?.contains_key("name") {
                        said::name_label(con, &twin, &name)?;
                    }
                    con.execute(
                        "UPDATE labels SET name=?,name_key=? WHERE id=?",
                        params![name, name_key(&name), twin],
                    )?;
                }
            } else {
                // the same label typed on two devices is one label, as when it is typed twice on one
                let (keep, gone) = if mine_first { (id.to_owned(), twin) } else { (twin, id.to_owned()) };
                pen.write_as(
                    vec![Op::Set("label", gone.clone(), [("into".to_owned(), json!(keep))].into_iter().collect())],
                    true,
                )?;
                pen.st.here("label", &gone, false)?;
                if keep == id {
                    fold(pen, w, &gone, id)?;
                } else {
                    w.done.remove(&keep);
                    if read::exists(con, "labels", id)? {
                        fold(pen, w, id, &keep)?;
                    }
                    return label(pen, w, &keep);
                }
            }
        }
    }
    if read::label(con, id)?.is_none_or(|l| l.fields != f) {
        write_label(con, id, &f)?;
        w.labels.insert(id.to_owned());
    }
    pen.st.here("label", id, true)?;
    Ok(true)
}

/// Whether «part of» said on two devices goes round in a circle, and this label's word is the oldest in it:
/// then it gives way, on every device the same one.
fn closes_circle(pen: &Pen, id: &str, field: &str) -> Result<bool> {
    let mut way: Vec<(String, (i64, String))> = Vec::new();
    let mut at = id.to_owned();
    loop {
        let Some(t) = pen.st.thing("label", &at)? else { return Ok(false) };
        let (Some(next), Some(s)) = (t.get(field).and_then(Value::as_str), t.newest(field)) else { return Ok(false) };
        way.push((at, (s.c, s.w.clone())));
        at = pen.st.canon(next)?;
        if at == id {
            return Ok(way.iter().all(|w| w.1 >= way[0].1));
        }
        if way.iter().any(|w| w.0 == at) || !pen.st.label_alive(&at)? {
            return Ok(false);
        }
    }
}

fn context(f: &Fields) -> rusqlite::types::Value {
    match text(f, "parent") {
        Some(p) => p.into(),
        None => 0i64.into(),
    }
}

/// Another label of the database with the same role, place, name and owner.
fn same_place(con: &Connection, id: &str, f: &Fields) -> Result<Option<String>> {
    let level = text(f, "level").unwrap_or_else(|| "own".into());
    let author: i64 = if f.contains_key("own") { 1 } else { 0 };
    Ok(con
        .prepare_cached(
            "SELECT id FROM labels WHERE role IS ?1 AND context_parent=?2 AND name=?3 AND level=?4
             AND (?4='shared' OR coalesce(author,0)=?5) AND id<>?6 LIMIT 1",
        )?
        .query_row(params![text(f, "role"), context(f), text(f, "name").unwrap_or_default(), level, author, id], |r| {
            r.get(0)
        })
        .optional()?)
}

fn free_name(con: &Connection, f: &Fields, name: &str) -> Result<String> {
    let mut n = 2;
    loop {
        let candidate = format!("{name} ({n})");
        let mut g = f.clone();
        g.insert("name".into(), json!(candidate));
        if same_place(con, "", &g)?.is_none() {
            return Ok(candidate);
        }
        n += 1;
    }
}

fn write_label(con: &Connection, id: &str, f: &Fields) -> Result<()> {
    let his = !f.contains_key("auto");
    let name = text(f, "name").unwrap_or_else(|| "?".into());
    let role = text(f, "role");
    let project = f.contains_key("p.project_root");
    // what he said the label is: first what he does not say any more goes, so that the archive's own is there again
    let of: Map<String, Value> =
        f.iter().filter_map(|(k, v)| Some((k.strip_prefix("p.")?.to_owned(), v.clone()))).collect();
    let facts = skrynia_store::upgrade::label_said(&name, &of);
    let guesses: Vec<(String, Option<String>)> = con
        .prepare_cached("SELECT what,value FROM label_guesses WHERE label_id=?")?
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (what, v) in said::label_facts(con, id)? {
        if !facts.iter().any(|(w, now)| *w == what && *now == v) {
            said::say_label(con, id, &what, None)?;
        }
    }
    // what the archive works out about the label stays as this device has it
    let before: Option<String> =
        con.prepare_cached("SELECT properties FROM labels WHERE id=?")?.query_row([id], |r| r.get(0)).optional()?;
    let mut props: Map<String, Value> = before
        .as_deref()
        .and_then(|p| serde_json::from_str::<Value>(p).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    props.retain(|k, _| !read::said_property(k, his, project) || f.contains_key(&format!("p.{k}")));
    for (k, v) in f {
        if let Some(k) = k.strip_prefix("p.") {
            props.insert(k.to_owned(), v.clone());
        }
    }
    let on = |k: &str| props.get(k).is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)) && *v != json!(0));
    let sensitive = on("sensitive") || (role.as_deref() == Some("service") && name == SENSITIVE);
    let nsfw = on("nsfw");
    let level = text(f, "level").unwrap_or_else(|| "own".into());
    let author = f.contains_key("own").then_some(1i64);
    let made = text(f, "made").unwrap_or_else(skrynia_store::now);
    let now = skrynia_store::now();
    if before.is_some() {
        con.prepare_cached(
            "UPDATE labels SET name=?2,name_key=?3,author=?4,level=?5,sensitive=?6,nsfw=?7,properties=?8,created_at=?9,
             updated_at=?10,role=?11,context_parent=?12 WHERE id=?1",
        )?
        .execute(params![id, name, name_key(&name), author, level, sensitive, nsfw, dumps(&Value::Object(props)), made, now,
            role, context(f)])?;
    } else {
        let service = role.as_deref().is_some_and(is_service_role);
        con.prepare_cached(
            "INSERT INTO labels(id,name,name_key,author,level,service,sensitive,nsfw,properties,created_at,updated_at,role,
             context_parent) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
        )?
        .execute(params![id, name, name_key(&name), author, level, service, sensitive, nsfw, dumps(&Value::Object(props)),
            made, now, role, context(f)])?;
    }
    for (what, v) in &facts {
        said::say_label(con, id, what, Some(v))?;
        // the archive's own waits under his word, as it did
        if let Some((_, own)) = guesses.iter().find(|g| g.0 == *what) {
            con.prepare_cached("INSERT OR IGNORE INTO label_guesses(label_id,what,value) VALUES(?,?,?)")?
                .execute(params![id, what, own])?;
        }
    }
    match text(f, "part_of") {
        Some(p) => {
            con.prepare_cached("DELETE FROM label_links WHERE from_id=? AND legacy=2 AND to_id<>?")?.execute([id, &p])?;
            con.prepare_cached(
                "INSERT INTO label_links(from_id,to_id,strength,direction,source,confirmed,updated_at,legacy)
                 VALUES(?1,?2,.99,'from_to','user',1,?3,2) ON CONFLICT(from_id,to_id,direction)
                 DO UPDATE SET strength=.99,source='user',confirmed=1,legacy=2 WHERE legacy<>2",
            )?
            .execute(params![id, p, now])?;
        }
        None => {
            con.prepare_cached("DELETE FROM label_links WHERE from_id=? AND legacy=2")?.execute([id])?;
        }
    }
    match text(f, "my_name") {
        Some(n) => {
            con.prepare_cached(
                "INSERT INTO personal_label_names(label_id,user_id,name,name_key) VALUES(?1,1,?2,?3)
                 ON CONFLICT(user_id,label_id) DO UPDATE SET name=?2,name_key=?3 WHERE name<>?2",
            )?
            .execute(params![id, n, name_key(&n)])?;
        }
        None => {
            con.prepare_cached("DELETE FROM personal_label_names WHERE label_id=? AND user_id=1")?.execute([id])?;
        }
    }
    let had: Vec<String> = con
        .prepare_cached("SELECT folded FROM label_aliases WHERE label_id=? AND user_id=1")?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for a in had.iter().filter(|a| !f.contains_key(&format!("a.{a}"))) {
        con.prepare_cached("DELETE FROM label_aliases WHERE label_id=? AND user_id=1 AND folded=?")?.execute([id, a])?;
    }
    for (k, v) in f {
        if let (Some(folded), Some(alias)) = (k.strip_prefix("a."), v.as_str()) {
            con.prepare_cached(
                "INSERT INTO label_aliases(label_id,user_id,alias,folded,name_key) VALUES(?1,1,?2,?3,?4)
                 ON CONFLICT(label_id,user_id,folded) DO UPDATE SET alias=?2,name_key=?4 WHERE alias<>?2",
            )?
            .execute(params![id, alias, folded, name_key(alias)])?;
        }
    }
    Ok(())
}

/// Files that carry a label by his word.
pub(crate) fn his_files(con: &Connection, id: &str) -> Result<BTreeSet<String>> {
    Ok(con
        .prepare_cached(
            "SELECT file_id FROM user_labels WHERE label_id=?1 UNION
             SELECT file_id FROM user_carried WHERE label_id=?1",
        )?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn drop_label(con: &Connection, w: &mut Work, id: &str) -> Result<()> {
    let files: BTreeSet<String> = con
        .prepare_cached("SELECT DISTINCT file_id FROM file_labels WHERE label_id=?")?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    w.files.extend(files);
    con.execute("DELETE FROM user_labels WHERE label_id=?", [id])?;
    con.execute("DELETE FROM user_carried WHERE label_id=?", [id])?;
    con.execute("DELETE FROM file_labels WHERE label_id=?", [id])?;
    con.execute(
        "DELETE FROM file_labels WHERE json_extract(properties,'$.мітка')=?1
         AND label_id IN (SELECT id FROM labels WHERE role='service' AND name=?2)",
        params![id, UNCERTAIN],
    )?;
    con.execute("DELETE FROM labels WHERE id=?", [id])?;
    Ok(())
}

/// Label `from` of this database becomes `to`: everything that points at it points there. His words about
/// it are written again from the journal by the caller's next step (they are his, not the row's).
fn fold(pen: &mut Pen, w: &mut Work, from: &str, to: &str) -> Result<()> {
    let con = pen.st.con;
    con.execute_batch("PRAGMA defer_foreign_keys=ON")?;
    let there = read::exists(con, "labels", to)?;
    let files = his_files(con, from)?;
    // his words are set aside whole and said again with the other label
    let aside: Vec<(&str, Vec<Vec<Sql>>)> = HIS_ROWS
        .iter()
        .map(|(table, columns)| {
            let mut st = con.prepare_cached(&format!("SELECT {columns} FROM {table} WHERE label_id=? ORDER BY rowid"))?;
            let n = st.column_count();
            let rows = st
                .query_map([from], |r| (0..n).map(|i| r.get(i)).collect::<rusqlite::Result<Vec<Sql>>>())?
                .collect::<rusqlite::Result<_>>()?;
            Ok((*table, rows))
        })
        .collect::<Result<_>>()?;
    for (table, _) in HIS_ROWS {
        con.execute(&format!("DELETE FROM {table} WHERE label_id=?"), [from])?;
    }
    // labels under it first: two of one name under one parent would stop it
    let under: Vec<(String, Option<String>)> = con
        .prepare_cached(
            "SELECT a.id,(SELECT b.id FROM labels b WHERE b.context_parent=?2 AND b.role IS a.role AND b.name=a.name
             AND b.level=a.level AND (a.level='shared' OR coalesce(b.author,0)=coalesce(a.author,0)) LIMIT 1)
             FROM labels a WHERE a.context_parent=?1",
        )?
        .query_map([from, to], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (child, twin) in under {
        if let Some(twin) = twin {
            let said = pen.st.thing("label", &child)?.is_some();
            let (gone, kept) = if said { (twin, child) } else { (child, twin) };
            if pen.st.thing("label", &gone)?.is_some() {
                pen.write_as(
                    vec![Op::Set("label", gone.clone(), [("into".to_owned(), json!(kept))].into_iter().collect())],
                    true,
                )?;
            }
            fold(pen, w, &gone, &kept)?;
        }
    }
    if there {
        con.execute("UPDATE labels SET context_parent=?2 WHERE context_parent=?1", [from, to])?;
    } else {
        con.execute("UPDATE labels SET id=?2 WHERE id=?1", [from, to])?;
        for table in ["user_label_facts", "label_guesses"] {
            con.execute(&format!("UPDATE {table} SET label_id=?2 WHERE label_id=?1"), [from, to])?;
        }
        con.execute("UPDATE labels SET context_parent=?2 WHERE context_parent=?1", [from, to])?;
    }
    for (table, column) in [
        ("file_labels", "label_id"),
        ("label_aliases", "label_id"),
        ("label_use", "label_id"),
        ("personal_label_names", "label_id"),
        ("previously_adopted_events", "label_id"),
        ("label_links", "from_id"),
        ("label_links", "to_id"),
        ("label_identifiers", "id"),
        ("label_slices", "label_id"),
        ("label_slices", "parent_id"),
    ] {
        con.execute(&format!("UPDATE OR IGNORE {table} SET {column}=?2 WHERE {column}=?1"), [from, to])?;
        con.execute(&format!("DELETE FROM {table} WHERE {column}=?1"), [from])?;
    }
    if there {
        con.execute("DELETE FROM labels WHERE id=?", [from])?;
    }
    for ((table, columns), (_, rows)) in HIS_ROWS.iter().zip(aside) {
        let marks = vec!["?"; columns.split(',').count()].join(",");
        // a word of his said with the other label stands; a carried membership gives way to any word of his
        let unless = match *table {
            "user_carried" => {
                " WHERE NOT EXISTS (SELECT 1 FROM user_labels u WHERE u.label_id=?1 AND u.file_id=?2 AND u.user_id=?3)"
            }
            "user_faces" => {
                " WHERE EXISTS (SELECT 1 FROM user_labels u WHERE u.label_id=?1 AND u.file_id=?2 AND u.user_id=?3)"
            }
            _ => " WHERE true",
        };
        for row in rows {
            let row = std::iter::once(Sql::Text(to.to_owned())).chain(row);
            con.prepare_cached(&format!(
                "INSERT INTO {table}(label_id,{columns}) SELECT ?,{marks}{unless} ON CONFLICT DO NOTHING"
            ))?
            .execute(rusqlite::params_from_iter(row))?;
        }
    }
    for f in files {
        mark_at(pen, w, to, &f)?;
    }
    w.labels.insert(to.to_owned());
    Ok(())
}

// ---------------------------------------------------------------- what is said of files

fn mark(pen: &mut Pen, w: &mut Work, id: &str) -> Result<()> {
    let (l, f) = halves(id);
    let kept = pen.st.canon(l)?;
    let f = f.to_owned();
    if !read::exists(pen.st.con, "files", &f)? {
        return pen.st.here("mark", id, false);
    }
    if !label(pen, w, &kept)? {
        return pen.st.here("mark", id, false);
    }
    mark_at(pen, w, &kept, &f)
}

/// Write what the journal says of a label on a file, when both are in the database.
fn mark_at(pen: &mut Pen, w: &mut Work, label: &str, file: &str) -> Result<()> {
    let con = pen.st.con;
    let now = read::mark(con, label, file)?;
    let Some((want, ids)) = pen.st.mark(label, file)? else {
        if now.is_some() {
            unsay(con, label, file)?;
            w.files.insert(file.to_owned());
            w.labels.insert(label.to_owned());
        }
        return Ok(());
    };
    for id in &ids {
        pen.st.here("mark", id, true)?;
    }
    if now.as_ref() == Some(&want) {
        return Ok(());
    }
    let yes = want.get("yes").and_then(Value::as_bool).unwrap_or(true);
    let how = text(&want, "how").unwrap_or_else(|| "set".into());
    let at = text(&want, "at").unwrap_or_else(skrynia_store::now);
    let word = if how == "confirmed" { "confirmed" } else { "set" };
    let (p, faces) = said::without_faces(want.get("p"));
    match text(&want, "as") {
        None => {
            con.prepare_cached(
                "INSERT INTO user_labels(file_id,label_id,user_id,yes,how,at,said) VALUES(?1,?2,1,?3,?4,?5,?6)
                 ON CONFLICT(file_id,label_id,user_id) DO UPDATE SET yes=?3,how=?4,at=?5,said=?6",
            )?
            .execute(params![file, label, yes, word, at, p])?;
            said::set_faces(con, file, label, &faces)?;
        }
        Some(who) => {
            unsay(con, label, file)?;
            let conf = want.get("conf").and_then(Value::as_f64).unwrap_or(0.99);
            // a guess of the archive is only ever that a file has the label
            let who = if who == "archive" && yes { "archive" } else { "historical" };
            con.prepare_cached(
                "INSERT INTO user_carried(file_id,label_id,user_id,who,yes,how,confidence,said,at) VALUES(?,?,1,?,?,?,?,?,?)",
            )?
            .execute(params![file, label, who, yes, word, conf, p, at])?;
        }
    }
    w.files.insert(file.to_owned());
    w.labels.insert(label.to_owned());
    Ok(())
}

/// Take away what is said of a label on a file.
fn unsay(con: &Connection, label: &str, file: &str) -> Result<()> {
    for table in ["user_labels", "user_carried"] {
        con.prepare_cached(&format!("DELETE FROM {table} WHERE label_id=? AND file_id=? AND user_id=1"))?
            .execute([label, file])?;
    }
    Ok(())
}

fn fact(pen: &mut Pen, w: &mut Work, file: &str) -> Result<()> {
    let con = pen.st.con;
    let Some(have) = read::fact(con, file)? else { return pen.st.here("fact", file, false) };
    let want = pen.st.thing("fact", file)?.map(|t| t.fields()).unwrap_or_default();
    pen.st.here("fact", file, true)?;
    if have == read::in_one_way(&want) {
        return Ok(());
    }
    said::set_facts(con, file, &read::facts_of(&want))?;
    w.read_again.insert(file.to_owned());
    Ok(())
}

fn origin(pen: &mut Pen, w: &mut Work, id: &str) -> Result<()> {
    let con = pen.st.con;
    let file = halves(id).0;
    if !read::exists(con, "files", file)? {
        return pen.st.here("origin", id, false);
    }
    let Some(t) = pen.st.thing("origin", id)? else { return Ok(()) };
    let f = t.fields();
    let alive = t.alive(&Seen::new());
    if let Some(path) = text(&f, "path") {
        if alive {
            let batch = f.get("batch").and_then(Value::as_i64);
            let n = con
                .prepare_cached(
                    "INSERT OR IGNORE INTO origins(file_id,batch_id,path,rel,mtime,ctime,parent_file_id,seen_at)
                     VALUES(?,?,?,?,?,?,?,?)",
                )?
                .execute(params![
                    file,
                    batch,
                    path,
                    text(&f, "rel").unwrap_or_default(),
                    text(&f, "mtime"),
                    text(&f, "ctime"),
                    text(&f, "parent"),
                    text(&f, "at").unwrap_or_else(skrynia_store::now)
                ])?;
            if n > 0 {
                // names and folders it came from are signals of what is on it
                w.read_again.insert(file.to_owned());
            }
        } else {
            con.prepare_cached("DELETE FROM origins WHERE file_id=? AND path=?")?.execute([file, &path])?;
        }
    }
    pen.st.here("origin", id, alive)
}

fn batch(pen: &mut Pen, id: &str) -> Result<()> {
    let Some(t) = pen.st.thing("batch", id)?.filter(|t| t.alive(&Seen::new())) else { return Ok(()) };
    let Ok(n) = id.parse::<i64>() else { return Ok(()) };
    let f = t.fields();
    if read::batch(pen.st.con, n)?.as_ref() != Some(&f) {
        pen.st
            .con
            .prepare_cached(
                "INSERT INTO batches(id,kind,root,user_id,started_at,finished_at,undone_at,stats)
                 VALUES(?1,?2,?3,1,?4,?5,?6,?7) ON CONFLICT(id) DO UPDATE SET kind=?2,root=?3,started_at=?4,
                 finished_at=?5,undone_at=?6,stats=?7",
            )?
            .execute(params![
                n,
                text(&f, "what").unwrap_or_else(|| "import".into()),
                text(&f, "root"),
                text(&f, "started").unwrap_or_default(),
                text(&f, "finished"),
                text(&f, "undone"),
                read::column_text(f.get("stats"), "{}")
            ])?;
    }
    pen.st.here("batch", id, true)
}

fn link(pen: &mut Pen, w: &mut Work, id: &str) -> Result<()> {
    let p: Vec<String> = id.split('|').map(str::to_owned).collect();
    let [from, to, dir] = p.as_slice() else { return Ok(()) };
    let strength = pen
        .st
        .thing("link", id)?
        .filter(|t| t.alive(&Seen::new()))
        .and_then(|t| t.get("strength").and_then(Value::as_f64));
    let con = pen.st.con;
    let ok = match strength {
        Some(s) if label(pen, w, from)? && label(pen, w, to)? => {
            let (from, to) = (pen.st.canon(from)?, pen.st.canon(to)?);
            if from != to {
                con.execute(
                    "INSERT INTO label_links(from_id,to_id,strength,direction,source,confirmed,updated_at,legacy)
                     VALUES(?1,?2,?3,?4,'user',1,?5,0) ON CONFLICT(from_id,to_id,direction)
                     DO UPDATE SET strength=?3,source='user',confirmed=1,legacy=0,updated_at=?5 WHERE strength<>?3",
                    params![from, to, s, dir, skrynia_store::now()],
                )?;
            }
            true
        }
        _ => {
            con.execute(
                "DELETE FROM label_links WHERE from_id=? AND to_id=? AND direction=? AND legacy=0 AND source='user'",
                [from, to, dir],
            )?;
            false
        }
    };
    pen.st.here("link", id, ok)
}

fn adopted(pen: &mut Pen, w: &mut Work, id: &str) -> Result<()> {
    let (l, f) = halves(id);
    let (l, f) = (pen.st.canon(l)?, f.to_owned());
    let alive = pen.st.thing("adopted", id)?.is_some_and(|t| t.alive(&Seen::new()));
    let ok = alive && read::exists(pen.st.con, "files", &f)? && label(pen, w, &l)?;
    if ok {
        pen.st.con.execute("INSERT OR IGNORE INTO previously_adopted_events(label_id,file_id) VALUES(?,?)", [&l, &f])?;
    } else if !alive {
        pen.st.con.execute("DELETE FROM previously_adopted_events WHERE label_id=? AND file_id=?", [&l, &f])?;
    }
    pen.st.here("adopted", id, ok)
}

/// Bring the answers of a key to what the journal says.
pub fn answers(pen: &mut Pen, key: &str) -> Result<()> {
    let Some(shape) = read::shape_of(key) else { return Ok(()) };
    let con = pen.st.con;
    let said = answers_said(&pen.st, key, shape)?;
    for id in said.iter().flat_map(|(_, _, ids)| ids) {
        pen.st.here("answer", id, true)?;
    }
    let all: Vec<(String, Value)> = said.into_iter().map(|(n, v, _)| (n, v)).collect();
    if !read::write_answers(con, key, shape, &all)? {
        return Ok(());
    }
    if key == NOT_PROJECTS {
        no_project(con)?;
    }
    // what the archive works out is built on his answers: it looks again
    queue::enqueue(con, "regroup", "", None, 40)?;
    Ok(())
}

/// An answer about copies as the database keeps it: what it is about, and its value.
pub(crate) fn example_row(f: &Fields) -> Option<(String, Value)> {
    let about = skrynia_import::dupmodel::about(&text(f, "a")?, &text(f, "b")?);
    // the pairs of one answer on another device stay one answer here
    let of = text(f, "answer").unwrap_or_default();
    let answer = u64::from_str_radix(&hash(&[&of])[..12], 16).unwrap_or(0);
    Some((about, json!({"y": f.get("y"), "x": f.get("x"), "answer": answer})))
}

/// The answers the archive learns copies from, as the journal says them; then it learns again.
fn examples(pen: &mut Pen, ids: &BTreeSet<String>) -> Result<()> {
    let con = pen.st.con;
    let mut said = Vec::new();
    for i in ids {
        if let Some(t) = pen.st.thing("example", i)? {
            said.push((t.last(), i, t));
        }
    }
    said.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    let mut changed = false;
    for (_, i, t) in said {
        let alive = t.alive(&Seen::new());
        pen.st.here("example", i, alive)?;
        let f = t.fields();
        let (Some(a), Some(b)) = (text(&f, "a"), text(&f, "b")) else { continue };
        let about = skrynia_import::dupmodel::about(&a, &b);
        let have = answers::get(con, COPY_EXAMPLES, &about)?;
        let same = |v: &Value| Some(&v["y"]) == f.get("y") && Some(&v["x"]) == f.get("x");
        if !alive {
            if have.is_some() {
                answers::take_back(con, COPY_EXAMPLES, &about)?;
                changed = true;
            }
        } else if !have.as_ref().is_some_and(same) {
            if let Some((about, v)) = example_row(&f) {
                answers::say(con, COPY_EXAMPLES, &about, &v)?;
                changed = true;
            }
        }
    }
    if changed {
        skrynia_import::dupmodel::Model::learn_again(con)?;
        queue::enqueue(con, "regroup", "", None, 40)?;
    }
    Ok(())
}

/// «Це просто папка» said on another device: what the archive made of the folder here goes, as it went
/// there, and the files are read again as ordinary ones.
fn no_project(con: &Connection) -> Result<()> {
    let said = "(SELECT value ->> '$' FROM user_answers WHERE what='not_projects')";
    let ids = |sql: &str| -> Result<Vec<String>> {
        Ok(con.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    };
    for l in ids(&format!("SELECT id FROM labels WHERE json_extract(properties,'$.project_root') IN {said}"))? {
        con.execute("DELETE FROM file_labels WHERE label_id=?", [&l])?;
        con.execute("DELETE FROM labels WHERE id=?", [&l])?;
    }
    for f in ids(&format!("SELECT id FROM files WHERE json_extract(extra,'$.project') IN {said}"))? {
        queue::enqueue(con, "parse", &f, None, 40)?;
    }
    Ok(())
}
