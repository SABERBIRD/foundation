//! Noticing every change of a transaction and writing it down in the same transaction (docs/journal.md,
//! section 6).
//!
//! Temporary triggers of the writing connection list which things a transaction touched ([`touch`]). Before
//! it commits, [`settle`] compares each with what the journal says already and writes the difference. Nothing
//! in the rest of the program has to know of the journal.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_store::answers::KEYS;
use skrynia_store::Result;

use crate::apply::{self, Work};
use crate::line::{hash, Fields, Seen};
use crate::pen::{Op, Pen};
use crate::read::{self, Shape};
use crate::state::{halves, State};
use crate::{ids_of, items};

/// What a transaction touched. A thing can be listed more than once: a rule against it would break the write
/// that touched it twice (a trigger takes the conflict rule of the statement that fired it). `op` rows carry a
/// change to write as it is; `outside`: nobody did it in Скриня; `itself`: Скриня did it with nobody asking;
/// `quiet`: nothing of it is new to the journal.
const TOUCH: &str = "
CREATE TEMP TABLE IF NOT EXISTS log_dirty(kind TEXT NOT NULL, id TEXT NOT NULL);
CREATE TEMP TRIGGER log_labels_i AFTER INSERT ON main.labels BEGIN INSERT INTO log_dirty VALUES('label', NEW.id); END;
CREATE TEMP TRIGGER log_labels_u AFTER UPDATE OF id,name,role,context_parent,level,author,properties ON main.labels BEGIN
  INSERT INTO log_dirty VALUES('label', NEW.id); INSERT INTO log_dirty VALUES('label', OLD.id); END;
CREATE TEMP TRIGGER log_labels_d AFTER DELETE ON main.labels BEGIN INSERT INTO log_dirty VALUES('label', OLD.id); END;
CREATE TEMP TRIGGER log_alias_i AFTER INSERT ON main.label_aliases BEGIN INSERT INTO log_dirty VALUES('label', NEW.label_id); END;
CREATE TEMP TRIGGER log_alias_u AFTER UPDATE ON main.label_aliases BEGIN
  INSERT INTO log_dirty VALUES('label', NEW.label_id); INSERT INTO log_dirty VALUES('label', OLD.label_id); END;
CREATE TEMP TRIGGER log_alias_d AFTER DELETE ON main.label_aliases BEGIN INSERT INTO log_dirty VALUES('label', OLD.label_id); END;
CREATE TEMP TRIGGER log_mine_i AFTER INSERT ON main.personal_label_names BEGIN INSERT INTO log_dirty VALUES('label', NEW.label_id); END;
CREATE TEMP TRIGGER log_mine_u AFTER UPDATE ON main.personal_label_names BEGIN INSERT INTO log_dirty VALUES('label', NEW.label_id); END;
CREATE TEMP TRIGGER log_mine_d AFTER DELETE ON main.personal_label_names BEGIN INSERT INTO log_dirty VALUES('label', OLD.label_id); END;
CREATE TEMP TRIGGER log_links_i AFTER INSERT ON main.label_links WHEN NEW.legacy<>1 BEGIN
  INSERT INTO log_dirty SELECT 'label', NEW.from_id WHERE NEW.legacy=2;
  INSERT INTO log_dirty SELECT 'link', NEW.from_id||'|'||NEW.to_id||'|'||NEW.direction WHERE NEW.legacy=0 AND NEW.source='user'; END;
CREATE TEMP TRIGGER log_links_u AFTER UPDATE ON main.label_links WHEN NEW.legacy<>1 OR OLD.legacy<>1 BEGIN
  INSERT INTO log_dirty SELECT 'label', NEW.from_id WHERE NEW.legacy=2 OR OLD.legacy=2;
  INSERT INTO log_dirty SELECT 'link', NEW.from_id||'|'||NEW.to_id||'|'||NEW.direction WHERE NEW.legacy=0 OR OLD.legacy=0; END;
CREATE TEMP TRIGGER log_links_d AFTER DELETE ON main.label_links WHEN OLD.legacy<>1 BEGIN
  INSERT INTO log_dirty SELECT 'label', OLD.from_id WHERE OLD.legacy=2;
  INSERT INTO log_dirty SELECT 'link', OLD.from_id||'|'||OLD.to_id||'|'||OLD.direction WHERE OLD.legacy=0 AND OLD.source='user'; END;
CREATE TEMP TRIGGER log_his_i AFTER INSERT ON main.user_labels BEGIN INSERT INTO log_dirty VALUES('mark', NEW.label_id||'|'||NEW.file_id); END;
CREATE TEMP TRIGGER log_his_u AFTER UPDATE ON main.user_labels BEGIN INSERT INTO log_dirty VALUES('mark', NEW.label_id||'|'||NEW.file_id); END;
CREATE TEMP TRIGGER log_his_d AFTER DELETE ON main.user_labels BEGIN INSERT INTO log_dirty VALUES('mark', OLD.label_id||'|'||OLD.file_id); END;
CREATE TEMP TRIGGER log_carried_i AFTER INSERT ON main.user_carried BEGIN INSERT INTO log_dirty VALUES('mark', NEW.label_id||'|'||NEW.file_id); END;
CREATE TEMP TRIGGER log_carried_u AFTER UPDATE ON main.user_carried BEGIN
  INSERT INTO log_dirty VALUES('mark', NEW.label_id||'|'||NEW.file_id); INSERT INTO log_dirty VALUES('mark', OLD.label_id||'|'||OLD.file_id); END;
CREATE TEMP TRIGGER log_carried_d AFTER DELETE ON main.user_carried BEGIN INSERT INTO log_dirty VALUES('mark', OLD.label_id||'|'||OLD.file_id); END;
CREATE TEMP TRIGGER log_faces_i AFTER INSERT ON main.user_faces BEGIN INSERT INTO log_dirty VALUES('mark', NEW.label_id||'|'||NEW.file_id); END;
CREATE TEMP TRIGGER log_faces_u AFTER UPDATE ON main.user_faces BEGIN
  INSERT INTO log_dirty VALUES('mark', NEW.label_id||'|'||NEW.file_id); INSERT INTO log_dirty VALUES('mark', OLD.label_id||'|'||OLD.file_id); END;
CREATE TEMP TRIGGER log_faces_d AFTER DELETE ON main.user_faces BEGIN INSERT INTO log_dirty VALUES('mark', OLD.label_id||'|'||OLD.file_id); END;
CREATE TEMP TRIGGER log_facts_i AFTER INSERT ON main.user_facts BEGIN INSERT INTO log_dirty VALUES('fact', NEW.file_id); END;
CREATE TEMP TRIGGER log_facts_u AFTER UPDATE ON main.user_facts BEGIN
  INSERT INTO log_dirty VALUES('fact', NEW.file_id); INSERT INTO log_dirty VALUES('fact', OLD.file_id); END;
CREATE TEMP TRIGGER log_facts_d AFTER DELETE ON main.user_facts BEGIN INSERT INTO log_dirty VALUES('fact', OLD.file_id); END;
CREATE TEMP TRIGGER log_is_i AFTER INSERT ON main.user_label_facts BEGIN INSERT INTO log_dirty VALUES('label', NEW.label_id); END;
CREATE TEMP TRIGGER log_is_u AFTER UPDATE ON main.user_label_facts BEGIN
  INSERT INTO log_dirty VALUES('label', NEW.label_id); INSERT INTO log_dirty VALUES('label', OLD.label_id); END;
CREATE TEMP TRIGGER log_is_d AFTER DELETE ON main.user_label_facts BEGIN INSERT INTO log_dirty VALUES('label', OLD.label_id); END;
CREATE TEMP TRIGGER log_files_i AFTER INSERT ON main.files BEGIN
  INSERT INTO log_dirty VALUES('new', NEW.id); INSERT INTO log_dirty VALUES('place', NEW.id); END;
CREATE TEMP TRIGGER log_files_u AFTER UPDATE OF trashed_at,trash_from,gone_at ON main.files
  WHEN OLD.trashed_at IS NOT NEW.trashed_at OR OLD.trash_from IS NOT NEW.trash_from OR OLD.gone_at IS NOT NEW.gone_at BEGIN
  INSERT INTO log_dirty VALUES('place', NEW.id); END;
CREATE TEMP TRIGGER log_files_d AFTER DELETE ON main.files BEGIN INSERT INTO log_dirty VALUES('place', OLD.id); END;
CREATE TEMP TRIGGER log_places_i AFTER INSERT ON main.locations BEGIN INSERT INTO log_dirty VALUES('place', NEW.file_id); END;
CREATE TEMP TRIGGER log_places_u AFTER UPDATE OF file_id,volume_id,rel_path ON main.locations BEGIN
  INSERT INTO log_dirty VALUES('place', NEW.file_id); INSERT INTO log_dirty VALUES('place', OLD.file_id); END;
CREATE TEMP TRIGGER log_places_d AFTER DELETE ON main.locations BEGIN INSERT INTO log_dirty VALUES('place', OLD.file_id); END;
CREATE TEMP TRIGGER log_more_i AFTER INSERT ON main.extra_places BEGIN INSERT INTO log_dirty VALUES('place', NEW.file_id); END;
CREATE TEMP TRIGGER log_more_u AFTER UPDATE ON main.extra_places BEGIN
  INSERT INTO log_dirty VALUES('place', NEW.file_id); INSERT INTO log_dirty VALUES('place', OLD.file_id); END;
CREATE TEMP TRIGGER log_more_d AFTER DELETE ON main.extra_places BEGIN INSERT INTO log_dirty VALUES('place', OLD.file_id); END;
CREATE TEMP TRIGGER log_origins_i AFTER INSERT ON main.origins BEGIN INSERT INTO log_dirty VALUES('origin', NEW.file_id); END;
CREATE TEMP TRIGGER log_origins_u AFTER UPDATE ON main.origins BEGIN
  INSERT INTO log_dirty VALUES('origin', NEW.file_id); INSERT INTO log_dirty VALUES('origin', OLD.file_id); END;
CREATE TEMP TRIGGER log_origins_d AFTER DELETE ON main.origins BEGIN INSERT INTO log_dirty VALUES('origin', OLD.file_id); END;
CREATE TEMP TRIGGER log_batches_i AFTER INSERT ON main.batches BEGIN INSERT INTO log_dirty VALUES('batch', NEW.id); END;
CREATE TEMP TRIGGER log_batches_u AFTER UPDATE ON main.batches BEGIN INSERT INTO log_dirty VALUES('batch', NEW.id); END;
CREATE TEMP TRIGGER log_batches_d AFTER DELETE ON main.batches BEGIN INSERT INTO log_dirty VALUES('batch', OLD.id); END;
CREATE TEMP TRIGGER log_answers_i AFTER INSERT ON main.user_answers BEGIN
  INSERT INTO log_dirty SELECT CASE NEW.what WHEN 'dups_example' THEN 'example' ELSE 'answer' END,
    CASE WHEN NEW.what='dups_example' THEN NEW.about WHEN NEW.what IN ('named_series','dismissed_finding')
    THEN NEW.what||':'||NEW.about ELSE NEW.what END; END;
CREATE TEMP TRIGGER log_answers_u AFTER UPDATE ON main.user_answers BEGIN
  INSERT INTO log_dirty SELECT CASE NEW.what WHEN 'dups_example' THEN 'example' ELSE 'answer' END,
    CASE WHEN NEW.what='dups_example' THEN NEW.about WHEN NEW.what IN ('named_series','dismissed_finding')
    THEN NEW.what||':'||NEW.about ELSE NEW.what END;
  INSERT INTO log_dirty SELECT CASE OLD.what WHEN 'dups_example' THEN 'example' ELSE 'answer' END,
    CASE WHEN OLD.what='dups_example' THEN OLD.about WHEN OLD.what IN ('named_series','dismissed_finding')
    THEN OLD.what||':'||OLD.about ELSE OLD.what END; END;
CREATE TEMP TRIGGER log_answers_d AFTER DELETE ON main.user_answers BEGIN
  INSERT INTO log_dirty SELECT CASE OLD.what WHEN 'dups_example' THEN 'example' ELSE 'answer' END,
    CASE WHEN OLD.what='dups_example' THEN OLD.about WHEN OLD.what IN ('named_series','dismissed_finding')
    THEN OLD.what||':'||OLD.about ELSE OLD.what END; END;
CREATE TEMP TRIGGER log_decisions_i AFTER INSERT ON main.decisions BEGIN INSERT INTO log_dirty VALUES('decision', NEW.id); END;
CREATE TEMP TRIGGER log_decisions_u AFTER UPDATE ON main.decisions BEGIN INSERT INTO log_dirty VALUES('decision', NEW.id); END;
CREATE TEMP TRIGGER log_acts_i AFTER INSERT ON main.journal WHEN NEW.action NOT IN ('add','copy-seen') BEGIN INSERT INTO log_dirty VALUES('act', NEW.id); END;
CREATE TEMP TRIGGER log_acts_u AFTER UPDATE ON main.journal BEGIN INSERT INTO log_dirty VALUES('act', NEW.id); END;
CREATE TEMP TRIGGER log_adopted_i AFTER INSERT ON main.previously_adopted_events BEGIN INSERT INTO log_dirty VALUES('adopted', NEW.label_id||'|'||NEW.file_id); END;
CREATE TEMP TRIGGER log_adopted_d AFTER DELETE ON main.previously_adopted_events BEGIN INSERT INTO log_dirty VALUES('adopted', OLD.label_id||'|'||OLD.file_id); END;
";

/// Make the triggers in the writing connection.
pub fn touch(con: &Connection) -> Result<()> {
    con.execute_batch(TOUCH)?;
    Ok(())
}

/// What runs at the end of every write. `failed` is set when something could not be written down: a full
/// check then writes it later. The user's change is never lost to it.
pub fn before_commit(failed: Arc<AtomicBool>) -> skrynia_store::BeforeCommit {
    Box::new(move |con| {
        let guarded = || -> Result<()> {
            let any = con.prepare_cached("SELECT 1 FROM temp.log_dirty LIMIT 1")?.exists([])?;
            if !any {
                return Ok(());
            }
            con.execute_batch("SAVEPOINT log_settle")?;
            let r = catch_unwind(AssertUnwindSafe(|| settle(con)))
                .unwrap_or(Err(skrynia_store::Error::JobPanicked));
            if r.is_err() {
                con.execute_batch("ROLLBACK TO log_settle")?;
            }
            con.execute_batch("RELEASE log_settle")?;
            con.execute("DELETE FROM temp.log_dirty", [])?;
            r
        };
        if let Err(e) = guarded() {
            failed.store(true, Ordering::SeqCst);
            eprintln!("журнал змін: {e}");
        }
    })
}

/// Note something for [`settle`] in the running transaction.
pub fn note(con: &Connection, kind: &str, id: &str) -> Result<()> {
    con.prepare_cached("INSERT INTO temp.log_dirty(kind,id) VALUES(?,?)")?.execute([kind, id])?;
    Ok(())
}

/// Write down what the transaction changed.
pub fn settle(con: &Connection) -> Result<()> {
    let mut touched: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    {
        let mut st = con.prepare_cached("SELECT kind,id FROM temp.log_dirty")?;
        for r in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (k, id) = r?;
            touched.entry(k).or_default().insert(id);
        }
    }
    con.execute("DELETE FROM temp.log_dirty", [])?;
    if touched.contains_key("quiet") {
        return Ok(());
    }
    let Some(mut pen) = Pen::new(con)? else { return Ok(()) };
    if touched.contains_key("outside") {
        pen.by = None;
    }
    if touched.contains_key("itself") {
        (pen.by, pen.auto) = (None, true);
    }
    // a file that came: what was said about it on another device, or before it was gone, is his base for it
    let new = touched.remove("new").unwrap_or_default();
    let mut work = Work::default();
    for f in &new {
        apply::arrived(&mut pen, &mut work, f)?;
    }
    apply::finish(con, &work)?;
    con.execute("DELETE FROM temp.log_dirty", [])?;
    write(&mut pen, &touched)
}

/// Compare things with the journal and write the difference.
pub fn write(pen: &mut Pen, touched: &BTreeMap<String, BTreeSet<String>>) -> Result<()> {
    let none = BTreeSet::new();
    let of = |k: &str| touched.get(k).unwrap_or(&none);
    let con = pen.st.con;
    // labels first: marks are said of the label as it stands
    let mut labels: BTreeSet<String> = of("label").clone();
    for m in of("mark").iter().chain(of("adopted")) {
        labels.insert(halves(m).0.to_owned());
    }
    for l in of("link") {
        labels.extend(l.split('|').take(2).map(str::to_owned));
    }
    let mut named = BTreeSet::new();
    for m in of("mark") {
        let (l, f) = halves(m);
        if read::mark(con, l, f)?.is_some() {
            named.insert(l.to_owned());
        }
    }
    named.extend(of("adopted").iter().map(|m| halves(m).0.to_owned()));
    named.extend(of("link").iter().flat_map(|l| l.split('|').take(2)).map(str::to_owned));
    let mut marks = of("mark").clone();
    let mut into = Vec::new();
    for i in of("into") {
        let (gone, kept) = halves(i);
        if read::exists(con, "labels", gone)? {
            continue;
        }
        if pen.st.thing("label", gone)?.is_some() {
            into.push(Op::Set("label", gone.to_owned(), [("into".to_owned(), json!(kept))].into_iter().collect()));
            named.insert(kept.to_owned());
            // what was said with the one is said with the other: of a file that had both, one word is left
            for own in pen.st.group(gone)? {
                for (id, _) in pen.st.under("mark", &format!("{own}|"))? {
                    marks.insert(format!("{kept}|{}", halves(&id).1));
                }
            }
        }
        labels.insert(kept.to_owned());
    }
    let merged = !into.is_empty();
    pen.write(into)?;
    // a label written down names the labels it stands under
    let mut ops = Vec::new();
    let mut done = BTreeSet::new();
    let mut next: Vec<(String, bool)> =
        labels.iter().map(|l| (l.clone(), named.contains(l))).collect();
    while let Some((l, named)) = next.pop() {
        if done.contains(&(l.clone(), true)) || !done.insert((l.clone(), named)) {
            continue;
        }
        if let Some(op) = label(pen, &l, named)? {
            if let Op::Set(_, _, f) = &op {
                if f.contains_key("into") {
                    // a merge taken back: what is said of the files of the label that stays is looked at again
                    let kept = pen.st.canon(&l)?;
                    marks.extend(apply::his_files(con, &kept)?.into_iter().map(|f| format!("{kept}|{f}")));
                }
                for k in ["parent", "part_of"] {
                    if let Some(p) = f.get(k).and_then(Value::as_str) {
                        next.push((p.to_owned(), true));
                    }
                }
            }
            ops.retain(|o| !matches!(o, Op::Set(_, id, _) | Op::Del(_, id) if *id == l));
            ops.push(op);
        }
    }
    ops.reverse();
    pen.write(ops)?;

    let mut ops = Vec::new();
    for b in of("batch") {
        ops.extend(plain(pen, "batch", b, read::batch(con, b.parse().unwrap_or(0))?)?);
    }
    for f in of("place") {
        ops.extend(items::changed(pen, f)?);
    }
    for f in of("fact") {
        ops.extend(fact(pen, f)?);
    }
    for f in of("origin") {
        ops.extend(origins(pen, f)?);
    }
    for m in &marks {
        ops.extend(mark(pen, m)?);
    }
    for l in of("link") {
        ops.extend(plain(pen, "link", l, read::link(con, l)?)?);
    }
    for a in of("adopted") {
        let (l, f) = halves(a);
        let is = con
            .prepare_cached("SELECT 1 FROM previously_adopted_events WHERE label_id=? AND file_id=?")?
            .exists([l, f])?;
        if is || read::exists(con, "labels", l)? {
            let want = is.then(|| [("yes".to_owned(), json!(true))].into_iter().collect());
            ops.extend(plain(pen, "adopted", a, want)?);
        }
    }
    let mut keys: BTreeSet<&str> = of("answer").iter().map(String::as_str).collect();
    if merged {
        keys.extend(KEYS.iter().map(|a| a.0));
    }
    for key in keys {
        ops.extend(answers(pen, key)?);
    }
    for about in of("example") {
        ops.extend(example(pen, about)?);
    }
    pen.write(ops)?;
    if merged {
        // his answers about a label that went into another are about that one now
        for (key, _) in KEYS {
            apply::answers(pen, key)?;
        }
    }
    for kind in ["decision", "act"] {
        for id in of(kind) {
            if let Some(op) = row(pen, kind, id.parse().unwrap_or(0))? {
                pen.write(vec![op])?;
            }
        }
    }
    for op in of("op") {
        // a change of a place, told by the look at the folder
        let v: Value = serde_json::from_str(op)?;
        let (Some("item"), Some(id)) = (v["on"].as_str(), v["id"].as_str()) else { continue };
        let said = pen.st.thing("item", id)?.filter(|t| t.alive(&Seen::new())).map(|t| t.fields());
        match v["set"].as_object() {
            Some(set) => {
                let mut set = set.clone();
                if let Some(said) = &said {
                    set.retain(|k, v| said.get(k).unwrap_or(&Value::Null) != v);
                }
                pen.write(vec![Op::Set("item", id.to_owned(), set)])?;
            }
            None if said.is_some() => pen.write(vec![Op::Del("item", id.to_owned())])?,
            None => {}
        }
    }
    Ok(())
}

/// The fields of `want` that the journal does not say yet, and `null` for those it still says. A thing that
/// is not alive is said whole.
pub fn difference(have: &Fields, alive: bool, want: &Fields) -> Fields {
    let mut out: Fields =
        want.iter().filter(|(k, v)| !alive || have.get(*k) != Some(v)).map(|(k, v)| (k.clone(), v.clone())).collect();
    for k in have.keys().filter(|k| !want.contains_key(*k)) {
        out.insert(k.clone(), Value::Null);
    }
    out
}

/// A thing whose fields are all there is to it. `None`: the database does not have it.
fn plain(pen: &Pen, kind: &'static str, id: &str, want: Option<Fields>) -> Result<Option<Op>> {
    let t = pen.st.thing(kind, id)?;
    let alive = t.as_ref().is_some_and(|t| t.alive(&Seen::new()));
    Ok(match want {
        Some(want) => {
            let have = t.map(|t| t.fields()).unwrap_or_default();
            let set = difference(&have, alive, &want);
            (!set.is_empty()).then(|| Op::Set(kind, id.to_owned(), set))
        }
        None => (alive && t.is_some_and(|t| t.here)).then(|| Op::Del(kind, id.to_owned())),
    })
}

/// `named`: something of his is said about the label, so it is written even when the archive made it.
fn label(pen: &Pen, id: &str, named: bool) -> Result<Option<Op>> {
    let st = &pen.st;
    let t = st.thing("label", id)?;
    let gone = st.canon(id)? != id;
    let alive = t.is_some() && (gone || st.label_alive(id)?);
    let Some(l) = read::label(st.con, id)? else {
        return Ok((alive && !gone && t.is_some_and(|t| t.here)).then(|| Op::Del("label", id.to_owned())));
    };
    if !l.his && !named && !alive {
        return Ok(None);
    }
    let mut have = t.map(|t| st.label_fields(id, &t)).transpose()?.unwrap_or_default();
    have.shift_remove("into");
    let mut want = l.fields;
    if !l.his && alive && have.contains_key("auto") {
        for k in read::NAMED_ONCE {
            match have.get(k) {
                Some(v) => want.insert(k.into(), v.clone()),
                None => want.shift_remove(k),
            };
        }
    }
    // the labels it names are said as they stand now
    for k in ["parent", "part_of"] {
        if let (Some(w), Some(h)) = (want.get(k).and_then(Value::as_str), have.get(k).and_then(Value::as_str)) {
            if w != h && st.canon(h)? == w {
                let h = json!(h);
                want.insert(k.into(), h);
            }
        }
    }
    let mut set = difference(&have, alive, &want);
    if gone {
        // taken out of the label it went into
        set.insert("into".into(), Value::Null);
    }
    Ok((!set.is_empty()).then(|| Op::Set("label", id.to_owned(), set)))
}

fn mark(pen: &Pen, id: &str) -> Result<Vec<Op>> {
    let st = &pen.st;
    let (l, f) = halves(id);
    // a label or a file that is gone takes what was said with it: nothing more to say
    if !read::exists(st.con, "labels", l)? || !read::exists(st.con, "files", f)? {
        return Ok(Vec::new());
    }
    let want = read::mark(st.con, l, f)?;
    let have = st.mark(l, f)?;
    let without_time = |m: &Fields| -> Fields { m.iter().filter(|(k, _)| *k != "at").map(|(k, v)| (k.clone(), v.clone())).collect() };
    Ok(match (want, have) {
        (None, None) => Vec::new(),
        (None, Some((_, ids))) => ids.into_iter().map(|i| Op::Del("mark", i)).collect(),
        (Some(w), Some((h, _))) if without_time(&w) == without_time(&h) => {
            // a merge writes his marks again: he said it when he said it
            if let (false, Some(at)) = (pen.only_look, h.get("at").and_then(Value::as_str)) {
                st.con
                    .prepare_cached("UPDATE user_labels SET at=?3 WHERE label_id=?1 AND file_id=?2 AND user_id=1 AND at<>?3")?
                    .execute([l, f, at])?;
            }
            Vec::new()
        }
        (Some(w), _) => {
            // said again whole, over whatever this thing said before
            let before = st.thing("mark", id)?.map(|t| t.fields()).unwrap_or_default();
            vec![Op::Set("mark", id.to_owned(), difference(&before, false, &w))]
        }
    })
}

fn origins(pen: &Pen, file: &str) -> Result<Vec<Op>> {
    if !read::exists(pen.st.con, "files", file)? {
        return Ok(Vec::new());
    }
    let want = read::origins(pen.st.con, file)?;
    let mut ops = Vec::new();
    for (id, t) in pen.st.about("origin", file)? {
        if !want.contains_key(&id) && t.here && t.alive(&Seen::new()) {
            ops.push(Op::Del("origin", id));
        }
    }
    for (id, mut w) in want {
        if let Some(at) = pen.st.thing("origin", &id)?.and_then(|t| t.get("at").cloned()) {
            w.insert("at".into(), at);
        }
        ops.extend(plain(pen, "origin", &id, Some(w))?);
    }
    Ok(ops)
}

/// Every label's id in some JSON as it stands now.
pub fn canon_in(st: &State, v: &Value) -> Result<Value> {
    Ok(match v {
        Value::String(s) if skrynia_store::journal::is_uuid_text(s) => json!(st.canon(s)?),
        Value::Array(a) => Value::Array(a.iter().map(|x| canon_in(st, x)).collect::<Result<_>>()?),
        Value::Object(m) => {
            let mut out = serde_json::Map::new();
            for (k, x) in m {
                out.insert(k.clone(), canon_in(st, x)?);
            }
            Value::Object(out)
        }
        v => v.clone(),
    })
}

/// The answers the journal says of one key, as the labels stand now, oldest first:
/// (what it is called, its value, the things that say it).
pub fn answers_said(st: &State, key: &str, shape: Shape) -> Result<Vec<(String, Value, Vec<String>)>> {
    let mut all: Vec<((i64, String), String, Value, Vec<String>)> = Vec::new();
    for (id, t) in st.under("answer", &format!("{key}/"))? {
        if !t.alive(&Seen::new()) {
            continue;
        }
        let Some(v) = t.get("v") else { continue };
        let rest = &id[key.len() + 1..];
        let (name, v) = match shape {
            Shape::One | Shape::After => (rest.to_owned(), v.clone()),
            Shape::Sets | Shape::Pairs | Shape::List => {
                let (n, e) = read::element(shape, &canon_in(st, v)?);
                if read::empty_now(shape, v, &e) {
                    continue;
                }
                (n, e)
            }
            Shape::Parts => {
                let part = rest.split('/').next().unwrap_or("");
                let (n, e) = read::element(Shape::List, &canon_in(st, v)?);
                (format!("{part}/{n}"), e)
            }
            Shape::PerLabel => {
                let (l, f) = halves(rest);
                (format!("{}|{f}", st.canon(l)?), v.clone())
            }
            Shape::Map => {
                let k = canon_in(st, &json!(rest))?;
                (k.as_str().unwrap_or("").to_owned(), v.clone())
            }
            // each device's own count: `key/what|device`
            Shape::Counts => (halves(rest).0.to_owned(), v.clone()),
        };
        let name = format!("{key}/{name}");
        let last = t.last();
        match all.iter_mut().find(|a| a.1 == name) {
            Some(a) => {
                if shape == Shape::Counts {
                    let sum = |i: usize| a.2[i].as_i64().unwrap_or(0) + v[i].as_i64().unwrap_or(0);
                    a.2 = json!([sum(0), sum(1)]);
                } else if last > a.0 {
                    a.2 = v;
                }
                a.0 = a.0.clone().max(last);
                a.3.push(id);
            }
            None => all.push((last, name, v, vec![id])),
        }
    }
    all.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    Ok(all.into_iter().map(|(_, n, v, i)| (n, v, i)).collect())
}

fn answers(pen: &Pen, touched: &str) -> Result<Vec<Op>> {
    let (key, Some(shape)) = (touched, read::shape_of(touched)) else { return Ok(Vec::new()) };
    let st = &pen.st;
    let now = read::answers(st.con, key, shape, &|v| canon_in(st, v))?;
    let said = answers_said(st, key, shape)?;
    let known: BTreeMap<&str, (&Value, &Vec<String>)> = said.iter().map(|(n, v, i)| (n.as_str(), (v, i))).collect();
    let set = |id: String, v: &Value| Op::Set("answer", id, [("v".to_owned(), v.clone())].into_iter().collect());
    let mut ops = Vec::new();
    if shape == Shape::Counts {
        for (id, v) in &now {
            // what the others counted is taken off: each device says its own
            let mine = format!("{id}|{}", pen.me);
            let of = |v: &Value, i: usize| v[i].as_i64().unwrap_or(0);
            let own = st.thing("answer", &mine)?.and_then(|t| t.get("v").cloned()).unwrap_or(json!([0, 0]));
            let all = known.get(id.as_str()).map_or(json!([0, 0]), |k| k.0.clone());
            let new = json!([of(v, 0) - (of(&all, 0) - of(&own, 0)), of(v, 1) - (of(&all, 1) - of(&own, 1))]);
            if new != own {
                ops.push(set(mine, &new));
            }
        }
        return Ok(ops);
    }
    for (id, v) in &now {
        if known.get(id.as_str()).is_none_or(|k| k.0 != v) {
            ops.push(set(id.clone(), v));
        }
    }
    let there: BTreeSet<&str> = now.iter().map(|(id, _)| id.as_str()).collect();
    for (n, _, ids) in &said {
        if !there.contains(n.as_str()) {
            for id in ids {
                if st.thing("answer", id)?.is_some_and(|t| t.here) {
                    ops.push(Op::Del("answer", id.clone()));
                }
            }
        }
    }
    Ok(ops)
}

/// What he said of a file.
fn fact(pen: &Pen, file: &str) -> Result<Option<Op>> {
    let Some(want) = read::fact(pen.st.con, file)? else { return Ok(None) };
    let have = pen.st.thing("fact", file)?.map(|t| t.fields()).unwrap_or_default();
    if read::in_one_way(&have) == want {
        return Ok(None);
    }
    let set = difference(&have, true, &want);
    Ok((!set.is_empty()).then(|| Op::Set("fact", file.to_owned(), set)))
}

/// An answer the archive learns copies from: two files, and whether they are copies.
fn example(pen: &Pen, about: &str) -> Result<Option<Op>> {
    let (id, want) = read::example(pen.st.con, about, &pen.me)?;
    let said = pen.st.thing("example", &id)?;
    let alive = said.as_ref().is_some_and(|t| t.alive(&Seen::new()));
    Ok(match want {
        Some(w) => {
            let same = said.is_some_and(|t| ["y", "x"].iter().all(|k| t.get(k) == w.get(*k)));
            (!(alive && same)).then(|| Op::Set("example", id, w))
        }
        None => (alive && said.is_some_and(|t| t.here)).then(|| Op::Del("example", id)),
    })
}

/// A row of an append-only table. The picture keeps only a mark of what it says, the row itself is in the
/// table and in the journal.
fn row(pen: &Pen, kind: &'static str, here: i64) -> Result<Option<Op>> {
    let con = pen.st.con;
    let Some(fields) = read::row(con, kind, here)? else { return Ok(None) };
    let known: Option<String> = con
        .prepare_cached("SELECT id FROM log_rows WHERE kind=? AND here=?")?
        .query_row(params![kind, here], |r| r.get(0))
        .optional()?;
    let what = hash(&[&skrynia_store::dumps(&Value::Object(fields.clone()))]);
    let mut id = known.clone().unwrap_or_else(|| what.clone());
    if known.is_none() {
        // the same said twice in one second is two rows
        let mut taken = con.prepare_cached("SELECT 1 FROM log_rows WHERE kind=? AND id=?")?;
        let mut n = 2;
        while taken.exists([kind, id.as_str()])? {
            id = format!("{what}-{n}");
            n += 1;
        }
        con.prepare_cached("INSERT OR IGNORE INTO log_rows(kind,here,id) VALUES(?,?,?)")?
            .execute(params![kind, here, id])?;
    }
    let said = pen.st.thing(kind, &id)?;
    if said.and_then(|t| t.get("row").cloned()) == Some(json!(what)) {
        return Ok(None);
    }
    let mut f = Fields::new();
    f.insert("row".into(), Value::Object(fields));
    Ok(Some(Op::Set(kind, id, f)))
}

// ---------------------------------------------------------------- looking through everything

/// Every thing of the database and of the journal that [`settle`] would have something to do for, found on
/// a reading connection. `step` is asked now and then whether to go on.
pub fn unwritten(con: &Connection, step: &mut dyn FnMut() -> bool) -> Result<Option<Vec<(String, String)>>> {
    let Some(mut pen) = Pen::new(con)? else { return Ok(Some(Vec::new())) };
    pen.only_look = true;
    let mut out: Vec<(String, String)> = Vec::new();
    let mut n = 0;
    let mut go = || {
        n += 1;
        n % 500 != 0 || step()
    };
    let named: BTreeSet<String> = ids_of(
        con,
        "SELECT label_id FROM user_labels UNION SELECT label_id FROM user_carried
         UNION SELECT label_id FROM previously_adopted_events
         UNION SELECT from_id FROM label_links WHERE legacy=0 AND source='user'
         UNION SELECT to_id FROM label_links WHERE legacy=0 AND source='user'
         UNION SELECT to_id FROM label_links WHERE legacy=2",
    )?;
    macro_rules! look {
        ($kind:expr, $ids:expr, |$id:ident| $new:expr) => {
            for $id in $ids {
                if !go() {
                    return Ok(None);
                }
                if $new {
                    out.push(($kind.to_owned(), $id.to_string()));
                }
            }
        };
    }
    let here = |kind: &str| -> Result<BTreeSet<String>> {
        ids_of(con, &format!("SELECT id FROM log_state WHERE kind='{kind}' AND here=1"))
    };
    let mut labels = ids_of(con, "SELECT id FROM labels")?;
    labels.extend(here("label")?);
    look!("label", labels, |l| label(&pen, &l, named.contains(&l))?.is_some());
    look!("batch", ids_of(con, "SELECT CAST(id AS TEXT) FROM batches")?, |b| plain(
        &pen,
        "batch",
        &b,
        read::batch(con, b.parse().unwrap_or(0))?
    )?
    .is_some());
    let files = ids_of(con, "SELECT id FROM files")?;
    look!("place", &files, |f| !items::changed(&pen, f)?.is_empty());
    look!("fact", &files, |f| fact(&pen, f)?.is_some());
    look!("origin", &files, |f| !origins(&pen, f)?.is_empty());
    let mut marks = ids_of(
        con,
        "SELECT label_id||'|'||file_id FROM user_labels WHERE user_id=1 UNION
         SELECT label_id||'|'||file_id FROM user_carried WHERE user_id=1",
    )?;
    for m in here("mark")? {
        let (l, f) = halves(&m);
        marks.insert(format!("{}|{f}", pen.st.canon(l)?));
    }
    look!("mark", marks, |m| !mark(&pen, &m)?.is_empty());
    let mut links = ids_of(
        con,
        "SELECT from_id||'|'||to_id||'|'||direction FROM label_links WHERE legacy=0 AND source='user'",
    )?;
    links.extend(here("link")?);
    look!("link", links, |l| plain(&pen, "link", &l, read::link(con, &l)?)?.is_some());
    let adopted = ids_of(con, "SELECT label_id||'|'||file_id FROM previously_adopted_events")?;
    let said = here("adopted")?;
    look!("adopted", adopted, |a| !said.contains(&a));
    let mut keys = ids_of(
        con,
        "SELECT DISTINCT CASE WHEN what IN ('named_series','dismissed_finding') THEN what||':'||about ELSE what END
         FROM user_answers WHERE what<>'dups_example'",
    )?;
    keys.extend(here("answer")?.iter().map(|a| read::key_of(a).to_owned()));
    look!("answer", keys, |k| !answers(&pen, &k)?.is_empty());
    let mut examples = ids_of(con, "SELECT about FROM user_answers WHERE what='dups_example'")?;
    for i in here("example")? {
        if let Some(t) = pen.st.thing("example", &i)? {
            let of = |k: &str| t.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
            examples.insert(skrynia_import::dupmodel::about(&of("a"), &of("b")));
        }
    }
    look!("example", examples, |e| example(&pen, &e)?.is_some());
    for (kind, table, _) in read::ROWS {
        let skip = if kind == "act" { " AND action NOT IN ('add','copy-seen')" } else { "" };
        let new = ids_of(
            con,
            &format!(
                "SELECT CAST(id AS TEXT) FROM {table} WHERE id NOT IN (SELECT here FROM log_rows WHERE kind='{kind}'){skip}"
            ),
        )?;
        out.extend(new.into_iter().map(|i| (kind.to_owned(), i)));
    }
    Ok(Some(out))
}
