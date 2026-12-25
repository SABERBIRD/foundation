//! The small files of the service folder that hold what the user entered: label notes, slices, answers to
//! stories, the examples the archive learns duplicates from, and the space's emoji.
//!
//! They stay ordinary files. The journal has each field of their heads and their text by themselves, so two
//! devices can change one note apart. What each file said when this device saw it last is kept
//! (`log_disk`), so a change here is told from a change that came from elsewhere.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rusqlite::{params, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_import::dupmodel::{Example, Model, MAX_EXAMPLES};
use skrynia_slices::front::{self, Doc};
use skrynia_store::{dumps, Priority, Result, Writer};

use crate::line::{hash, Fields, Seen};
use crate::pen::{Op, Pen};
use crate::Changes;

/// The folders of notes in the service folder, and what their files end with.
const FOLDERS: [(&str, &str); 4] =
    [("labels", "md"), ("labels/об'єднані", "md"), ("slices", "md"), ("stories", "json")];
const SPACE: &str = "space.json";
const EXAMPLES: &str = "dups/learning.json";

/// A file as it is on the disk now: its size and time, to see a change without reading.
type Stamp = (i64, i64);

pub(crate) fn stamp(p: &Path) -> Option<Stamp> {
    let m = fs::metadata(p).ok()?;
    let at = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((m.len() as i64, at.as_micros() as i64))
}

fn service(space: &Path) -> PathBuf {
    space.join(skrynia_home::SERVICE)
}

/// The name of a note in `log_disk`.
fn disk_name(rel: &str) -> String {
    format!("{}/{rel}", skrynia_home::SERVICE)
}

fn read_doc(p: &Path) -> Option<Fields> {
    let text = fs::read_to_string(p).ok()?;
    let mut f = Fields::new();
    if p.extension().is_some_and(|e| e == "json") {
        for (k, v) in serde_json::from_str::<Value>(&text).ok()?.as_object()? {
            match (k.as_str(), v.as_array()) {
                ("declined", Some(list)) => {
                    f.extend(list.iter().filter_map(Value::as_str).map(|d| (format!("no.{d}"), json!(true))));
                }
                _ => {
                    f.insert(format!("h.{k}"), v.clone());
                }
            }
        }
        // an empty list is still a file
        f.entry("text").or_insert(json!(""));
        return Some(f);
    }
    match front::parse(&text) {
        Ok(d) => {
            f.extend(d.head.into_iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (format!("h.{k}"), v)));
            f.insert("text".into(), json!(d.body));
        }
        // a head that does not read is kept as the user left it
        Err(_) => {
            f.insert("raw".into(), json!(text));
        }
    }
    Some(f)
}

fn write_doc(p: &Path, f: &Fields) -> std::io::Result<()> {
    let head = |prefix: &str| -> Map<String, Value> {
        f.iter().filter_map(|(k, v)| Some((k.strip_prefix(prefix)?.to_owned(), v.clone()))).collect()
    };
    if let Some(d) = p.parent() {
        fs::create_dir_all(d)?;
    }
    let whole = |text: String| {
        let tmp = p.with_extension("part");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, p)
    };
    if p.extension().is_some_and(|e| e == "json") {
        let mut m = head("h.");
        let no: BTreeSet<String> = head("no.").into_iter().map(|(k, _)| k).collect();
        m.insert("declined".into(), json!(no));
        return whole(serde_json::to_string_pretty(&Value::Object(m))?);
    }
    if let Some(raw) = f.get("raw").and_then(Value::as_str) {
        return whole(raw.to_owned());
    }
    // the fields everyone looks for first, then the rest by name
    let mut h = head("h.");
    let mut out = Map::new();
    for k in ["skrynia", "format", "id", "name", "aliases"] {
        if let Some(v) = h.shift_remove(k) {
            out.insert(k.into(), v);
        }
    }
    let mut rest: Vec<(String, Value)> = h.into_iter().collect();
    rest.sort_by(|a, b| a.0.cmp(&b.0));
    out.extend(rest);
    let body = f.get("text").and_then(Value::as_str).unwrap_or("").to_owned();
    whole(front::render(&Doc { head: out, body }))
}

fn emoji(space: &Path) -> Option<Fields> {
    let v: Value = serde_json::from_str(&fs::read_to_string(service(space).join(SPACE)).ok()?).ok()?;
    let e = v["emoji"].as_str().filter(|e| !e.is_empty())?;
    Some([("emoji".to_owned(), json!(e))].into_iter().collect())
}

fn write_emoji(space: &Path, f: &Fields) -> std::io::Result<()> {
    let p = service(space).join(SPACE);
    let mut v: Value = serde_json::from_str(&fs::read_to_string(&p)?)?;
    match f.get("emoji") {
        Some(e) => v["emoji"] = e.clone(),
        None => {
            if let Some(m) = v.as_object_mut() {
                m.shift_remove("emoji");
            }
        }
    }
    let tmp = p.with_extension("part");
    fs::write(&tmp, serde_json::to_string_pretty(&v)?)?;
    fs::rename(&tmp, &p)
}

fn on_disk(space: &Path, kind: &str, rel: &str) -> Option<Fields> {
    if kind == "space" {
        emoji(space)
    } else {
        read_doc(&service(space).join(rel))
    }
}

/// Bring one note and the journal together. What changed here since it was seen last is written down; what
/// changed elsewhere goes into the file. Runs inside a write.
fn meet(pen: &mut Pen, space: &Path, kind: &'static str, id: &str) -> Result<()> {
    let con = pen.st.con;
    let rel = if kind == "space" { SPACE } else { id };
    let path = service(space).join(rel);
    let name = disk_name(rel);
    let seen: Option<(Stamp, Fields)> = con
        .prepare_cached("SELECT size,at,file FROM log_disk WHERE path=?")?
        .query_row([&name], |r| Ok(((r.get(0)?, r.get(1)?), r.get::<_, String>(2)?)))
        .optional()?
        .map(|(s, f)| (s, serde_json::from_str(&f).unwrap_or_default()));
    let now = stamp(&path);
    let same = now.is_some() && now == seen.as_ref().map(|s| s.0);
    let disk = match (&seen, same) {
        (Some((_, f)), true) => Some(f.clone()),
        _ if now.is_none() => None,
        _ => match on_disk(space, kind, rel) {
            Some(f) => Some(f),
            // held by another program, or half written: the next check
            None if kind == "doc" => return Ok(()),
            None => None,
        },
    };
    let base = seen.map(|s| s.1);
    let said = pen.st.thing(kind, id)?;
    let alive = said.as_ref().is_some_and(|t| t.alive(&Seen::new()));
    let have = said.map(|t| t.fields()).unwrap_or_default();
    match (&disk, &base) {
        (Some(d), _) => {
            let empty = Fields::new();
            let b = base.as_ref().unwrap_or(&empty);
            let mut set = Fields::new();
            for k in d.keys().chain(b.keys()) {
                let (is, was) = (d.get(k), b.get(k));
                if is != was && (!alive || have.get(k) != is) {
                    set.insert(k.clone(), is.cloned().unwrap_or(Value::Null));
                }
            }
            if !alive && !set.is_empty() {
                // said whole: what a deletion covered does not come back with it
                set = d.clone();
                for k in have.keys().filter(|k| !d.contains_key(*k)) {
                    set.insert(k.clone(), Value::Null);
                }
            }
            if !set.is_empty() {
                pen.write(vec![Op::Set(kind, id.to_owned(), set)])?;
            }
        }
        (None, Some(b)) if alive && !b.is_empty() => {
            if kind == "doc" {
                pen.write(vec![Op::Del(kind, id.to_owned())])?;
            } else {
                let nothing = b.keys().map(|k| (k.clone(), Value::Null)).collect();
                pen.write(vec![Op::Set(kind, id.to_owned(), nothing)])?;
            }
        }
        _ => {}
    }
    let want = pen.st.thing(kind, id)?.filter(|t| t.alive(&Seen::new())).map(|t| t.fields());
    if want != disk {
        let done = match &want {
            Some(f) if kind == "space" => write_emoji(space, f),
            Some(f) => write_doc(&path, f),
            None if kind == "doc" => fs::remove_file(&path),
            None => write_emoji(space, &Fields::new()),
        };
        if let Err(e) = done {
            // the folder can be read only now: the next check tries again
            eprintln!("нотатка {rel}: {e}");
            return Ok(());
        }
    }
    pen.st.here(kind, id, want.is_some())?;
    match (want, stamp(&path)) {
        (Some(f), Some((size, at))) => {
            con.prepare_cached("INSERT OR REPLACE INTO log_disk(path,size,at,file) VALUES(?,?,?,?)")?
                .execute(params![name, size, at, dumps(&Value::Object(f))])?;
        }
        _ => {
            con.prepare_cached("DELETE FROM log_disk WHERE path=?")?.execute([&name])?;
        }
    }
    Ok(())
}

/// The examples the archive learns duplicates from: one answer for each two files, the newest.
fn examples(pen: &mut Pen, space: &Path) -> Result<()> {
    let con = pen.st.con;
    let name = disk_name(EXAMPLES);
    let path = service(space).join(EXAMPLES);
    let seen: Option<Stamp> = con
        .query_row("SELECT size,at FROM log_disk WHERE path=?", [&name], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let mut model = Model::load(space);
    let id = |e: &Example| {
        let (a, b) = if e.a <= e.b { (&e.a, &e.b) } else { (&e.b, &e.a) };
        hash(&[a, b])
    };
    let says = |f: &Fields, e: &Example| f.get("y") == Some(&json!(e.y)) && f.get("x") == Some(&json!(e.x));
    if stamp(&path) != seen {
        let mut ops = Vec::new();
        let mut here = BTreeSet::new();
        for e in &model.examples {
            let i = id(e);
            let said = pen.st.thing("example", &i)?;
            let alive = said.as_ref().is_some_and(|t| t.alive(&Seen::new()));
            if !(alive && said.is_some_and(|t| says(&t.fields(), e))) {
                let f = json!({"a": e.a, "b": e.b, "y": e.y, "x": e.x, "answer": format!("{}:{}", pen.me, e.answer)});
                ops.push(Op::Set("example", i.clone(), f.as_object().cloned().unwrap_or_default()));
            }
            here.insert(i);
        }
        // a full list forgets its oldest: that is not a word of his
        if model.examples.len() < MAX_EXAMPLES {
            for i in crate::ids_of(con, "SELECT id FROM log_state WHERE kind='example' AND here=1")? {
                if !here.contains(&i) && pen.st.thing("example", &i)?.is_some_and(|t| t.alive(&Seen::new())) {
                    ops.push(Op::Del("example", i));
                }
            }
        }
        pen.write(ops)?;
    }
    let mut said = Vec::new();
    for i in pen.st.ids("example")? {
        if let Some(t) = pen.st.thing("example", &i)?.filter(|t| t.alive(&Seen::new())) {
            said.push((t.last(), i, t.fields()));
        }
    }
    said.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    let from = said.len().saturating_sub(MAX_EXAMPLES);
    let mut had: BTreeMap<String, Example> = model.examples.drain(..).map(|e| (id(&e), e)).collect();
    let mut changed = false;
    for (_, i, f) in &said[from..] {
        pen.st.here("example", i, true)?;
        match had.remove(i) {
            Some(e) if says(f, &e) => model.examples.push(e),
            _ => {
                changed = true;
                let f = Value::Object(f.clone());
                let x: Vec<f64> = f["x"].as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
                let (Some(a), Some(b), Some(y), Ok(x)) =
                    (f["a"].as_str(), f["b"].as_str(), f["y"].as_f64(), x.try_into())
                else {
                    continue;
                };
                // the pairs of one answer on another device stay one answer here
                let answer =
                    u64::from_str_radix(&hash(&[f["answer"].as_str().unwrap_or("")])[..12], 16).unwrap_or(0);
                model.examples.push(Example { a: a.to_owned(), b: b.to_owned(), y, x, answer });
            }
        }
    }
    if changed || !had.is_empty() {
        model.learn();
        if let Err(e) = model.save(space) {
            eprintln!("приклади дублів: {e}");
            return Ok(());
        }
    }
    match stamp(&path) {
        Some((size, at)) => con.execute(
            "INSERT OR REPLACE INTO log_disk(path,size,at,file) VALUES(?,?,?,'')",
            params![name, size, at],
        )?,
        None => con.execute("DELETE FROM log_disk WHERE path=?", [&name])?,
    };
    Ok(())
}

/// The notes there are on the disk or were seen there.
fn all(pen: &Pen, space: &Path) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for (folder, ending) in FOLDERS {
        for e in fs::read_dir(service(space).join(folder)).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if e.path().is_file() && !name.starts_with('.') && name.ends_with(&format!(".{ending}")) {
                out.insert(format!("{folder}/{name}"));
            }
        }
    }
    let head = disk_name("");
    let seen = crate::ids_of(pen.st.con, &format!("SELECT path FROM log_disk WHERE path>='{head}' AND path<'{head}~'"))?;
    out.extend(
        seen.into_iter()
            .filter_map(|p| p.strip_prefix(&head).map(str::to_owned))
            .filter(|p| p != SPACE && p != EXAMPLES),
    );
    Ok(out)
}

/// Whether a note's file differs from what was seen last, without reading it.
fn changed(con: &rusqlite::Connection, space: &Path, rel: &str) -> Result<bool> {
    let seen: Option<Stamp> = con
        .prepare_cached("SELECT size,at FROM log_disk WHERE path=?")?
        .query_row([disk_name(rel)], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(seen != stamp(&service(space).join(rel)))
}

/// Bring every note of the space and the journal together.
pub fn check(c: &Changes, writer: &Writer) -> Result<()> {
    let reader = skrynia_store::Archive::reader(writer.path())?;
    let Some(pen) = Pen::new(&reader)? else { return Ok(()) };
    let space = c.space().to_path_buf();
    let mut some: Vec<String> = Vec::new();
    for rel in all(&pen, &space)? {
        if changed(&reader, &space, &rel)? {
            some.push(rel);
        }
    }
    // notes that came from elsewhere and are not on the disk yet
    let waiting = crate::ids_of(&reader, "SELECT id FROM log_state WHERE kind='doc' AND here=0")?;
    for id in waiting {
        if pen.st.thing("doc", &id)?.is_some_and(|t| t.alive(&Seen::new())) {
            some.push(id);
        }
    }
    let (emoji, dups) = (changed(&reader, &space, SPACE)?, changed(&reader, &space, EXAMPLES)?);
    if some.is_empty() && !emoji && !dups {
        return Ok(());
    }
    writer
        .submit_quietly(Priority::Background, move |con| {
            let Some(mut pen) = Pen::new(con)? else { return Ok(()) };
            for id in &some {
                if safe(id) {
                    meet(&mut pen, &space, "doc", id)?;
                }
            }
            if emoji {
                meet(&mut pen, &space, "space", "")?;
            }
            if dups {
                examples(&mut pen, &space)?;
            }
            Ok(())
        })
        .wait()
}

/// Only a file of the folders of notes is ever written: a journal from elsewhere names it.
fn safe(id: &str) -> bool {
    FOLDERS.iter().any(|(folder, ending)| {
        id.strip_prefix(folder)
            .and_then(|r| r.strip_prefix('/'))
            .is_some_and(|n| !n.is_empty() && !n.starts_with('.') && !n.contains(['/', '\\', ':']) && n.ends_with(&format!(".{ending}")))
    })
}

/// Put what came from other devices into the files.
pub fn to_disk(pen: &Pen, touched: &BTreeMap<String, BTreeSet<String>>) -> Result<()> {
    let none = BTreeSet::new();
    let of = |k: &str| touched.get(k).unwrap_or(&none);
    if of("doc").is_empty() && of("space").is_empty() && of("example").is_empty() {
        return Ok(());
    }
    let Some(space) = pen.st.meta("space")?.map(PathBuf::from) else { return Ok(()) };
    let Some(mut pen) = Pen::new(pen.st.con)? else { return Ok(()) };
    for id in of("doc").iter().filter(|i| safe(i)) {
        meet(&mut pen, &space, "doc", id)?;
    }
    if of("space").contains("") {
        meet(&mut pen, &space, "space", "")?;
    }
    if !of("example").is_empty() {
        examples(&mut pen, &space)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_reads_back_as_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Море.md");
        fs::write(&p, "---\nskrynia: label\nid: abc\naliases:\n  - Sea\nmine: 5\n---\nОпис\n\nдалі\n").unwrap();
        let f = read_doc(&p).unwrap();
        assert_eq!(f["h.aliases"], json!(["Sea"]));
        assert_eq!(f["text"], json!("Опис\n\nдалі\n"));
        write_doc(&p, &f).unwrap();
        assert_eq!(read_doc(&p).unwrap(), f);
        let j = dir.path().join("Розповідь.json");
        fs::write(&j, "{\"declined\":[\"a\",\"b\"]}").unwrap();
        let f = read_doc(&j).unwrap();
        assert_eq!(f["no.a"], json!(true));
        write_doc(&j, &f).unwrap();
        assert_eq!(read_doc(&j).unwrap(), f);
    }

    #[test]
    fn a_journal_names_only_notes() {
        assert!(safe("labels/Море.md"));
        assert!(safe("labels/об'єднані/Море.md"));
        for bad in ["labels/../../x.md", "labels/.x.md", "../x.md", "journal/x/own/000001.jsonl", "labels/x.exe", "x.md", "labels/C:x.md"] {
            assert!(!safe(bad), "{bad}");
        }
    }
}
