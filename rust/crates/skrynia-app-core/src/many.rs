//! Several spaces in one window (docs/decisions.md, "Several spaces in one window: how it is built").
//!
//! Each space keeps its own archive; nothing here joins their data. The window's «Усі сховища» asks every
//! space and puts the answers together:
//!
//! - [`filter`]: the grid of «Усі файли» over several spaces, by date, a file with the same bytes in two
//!   spaces as one tile that names both;
//! - [`suggest`], [`labels`]: labels by name, one word finds a label of that name in every space;
//! - [`overview`]: the counts of every space added up;
//! - [`tag`]: the ids of an answer marked with their space (`§3§<id>`), so that a later call with one of
//!   them goes to the space it came from;
//! - [`emoji`], [`set_emoji`]: the space's emoji, kept in the space (`.skrynia/space.json`), so it travels
//!   with the folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::{err, slices, Core, Res};

/// The mark that starts an id tagged with its space: `§<number>§<id>`.
pub const MARK: char = '§';

/// `id` tagged with the space numbered `num`.
pub fn tagged(num: u32, id: &str) -> String {
    format!("{MARK}{num}{MARK}{id}")
}

/// The space number and the id of a tagged id; `None` for an id with no tag.
pub fn untag(s: &str) -> Option<(u32, &str)> {
    let rest = s.strip_prefix(MARK)?;
    let (num, id) = rest.split_once(MARK)?;
    Some((num.parse().ok()?, id))
}

/// A file's id: the SHA-256 of its content, 64 hex digits.
pub fn is_file_id(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A label's id: a UUID.
pub fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

fn wants_tag(s: &str) -> bool {
    is_file_id(s) || is_uuid(s)
}

/// Tag every file and label id in an answer (strings and the keys of objects) with the space `num`.
pub fn tag(v: &mut Value, num: u32) {
    match v {
        Value::String(s) if wants_tag(s) => *s = tagged(num, s),
        Value::Array(a) => a.iter_mut().for_each(|x| tag(x, num)),
        Value::Object(m) => {
            let old = std::mem::take(m);
            for (k, mut x) in old {
                tag(&mut x, num);
                let k = if wants_tag(&k) { tagged(num, &k) } else { k };
                m.insert(k, x);
            }
        }
        _ => {}
    }
}

/// The same answer with every tag taken off.
pub fn untag_all(v: &mut Value) {
    match v {
        Value::String(s) => {
            if let Some((_, id)) = untag(s) {
                *s = id.to_string();
            }
        }
        Value::Array(a) => a.iter_mut().for_each(untag_all),
        Value::Object(m) => {
            let old = std::mem::take(m);
            for (k, mut x) in old {
                untag_all(&mut x);
                let k = untag(&k).map(|(_, id)| id.to_string()).unwrap_or(k);
                m.insert(k, x);
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- the space's emoji

fn space_file(data: &Path) -> PathBuf {
    data.join(".skrynia").join("space.json")
}

/// The emoji chosen for the space in this folder, if one was.
pub fn emoji(data: &Path) -> Option<String> {
    let text = std::fs::read_to_string(space_file(data)).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v["emoji"].as_str().filter(|e| !e.is_empty()).map(str::to_string)
}

/// Keep the space's emoji in the space (other keys of the file are kept as they are).
pub fn set_emoji(data: &Path, emoji: &str) -> Res<()> {
    let emoji = emoji.trim();
    if emoji.is_empty() || emoji.chars().count() > 16 {
        return Err("вибери емодзі".into());
    }
    let p = space_file(data);
    let mut v: Value = std::fs::read_to_string(&p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    v["emoji"] = json!(emoji);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    std::fs::write(&p, serde_json::to_string_pretty(&v).unwrap()).map_err(err)
}

// ---------------------------------------------------------------- answers put together

/// A label of the query is looked up by its name in each space: one word finds every label with it
/// (docs/decisions.md 2026-12-09, "names are not merged").
fn by_names(query: &Value) -> Value {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.remove("id");
                m.values_mut().for_each(strip);
            }
            Value::Array(a) => a.iter_mut().for_each(strip),
            _ => {}
        }
    }
    let mut q = query.clone();
    untag_all(&mut q);
    if let Some(f) = q.get_mut("filter") {
        strip(f);
    }
    q
}

fn newest(query: &Value) -> bool {
    query["sort"].as_str() != Some("oldest")
}

/// One page of «Усі файли» over several spaces: the files of every space by date, each tile tagged with
/// its space (`space`, and `spaces` when the same file lies in more than one), its id tagged too. A space
/// where the filter finds nothing that it knows (a label it does not have) simply adds no file; when no
/// space can run it, the first space's error is the answer.
pub fn filter(spaces: &[(u32, &Core)], query: &Value, limit: usize, offset: usize) -> Res<Value> {
    let q = by_names(query);
    let want = offset + limit;
    let mut total = 0i64;
    let mut months: HashMap<String, i64> = HashMap::new();
    // (when, id, space)
    let mut rows: Vec<(String, String, usize)> = Vec::new();
    let mut first_error = None;
    let mut ran = 0;
    for (i, (_, core)) in spaces.iter().enumerate() {
        match slices::run_ids(core, &q, want, 0) {
            Ok((n, ids, whens, ms)) => {
                ran += 1;
                total += n;
                for (m, k) in ms {
                    *months.entry(m).or_default() += k;
                }
                for (id, when) in ids.into_iter().zip(whens) {
                    rows.push((when.unwrap_or_default(), id, i));
                }
            }
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    if ran == 0 {
        if let Some(e) = first_error {
            return Err(e);
        }
    }
    let new = newest(&q);
    rows.sort_by(|a, b| {
        let by_when = if new { b.0.cmp(&a.0) } else { a.0.cmp(&b.0) };
        by_when.then_with(|| a.1.cmp(&b.1)).then(a.2.cmp(&b.2))
    });
    // the same file in two spaces: one tile, that knows both
    let mut place: HashMap<String, usize> = HashMap::new();
    let mut merged: Vec<(String, String, Vec<usize>)> = Vec::new();
    for (when, id, i) in rows {
        match place.get(&id) {
            Some(&at) => merged[at].2.push(i),
            None => {
                place.insert(id.clone(), merged.len());
                merged.push((when, id, vec![i]));
            }
        }
    }
    let page: Vec<&(String, String, Vec<usize>)> = merged.iter().skip(offset).take(limit).collect();
    // the tiles, read from the space each file is shown from
    let mut files = Vec::with_capacity(page.len());
    for (when, id, at) in page {
        let (num, core) = spaces[at[0]];
        let mut h = slices::hits(core, std::slice::from_ref(id), &[Some(when.clone()).filter(|w| !w.is_empty())])?
            .pop()
            .unwrap_or(Value::Null);
        tag(&mut h, num);
        h["space"] = json!(num);
        h["spaces"] = json!(at.iter().map(|&i| spaces[i].0).collect::<Vec<_>>());
        files.push(h);
    }
    let mut ms: Vec<(String, i64)> = months.into_iter().collect();
    ms.sort_by(|a, b| if new { b.0.cmp(&a.0) } else { a.0.cmp(&b.0) });
    let months: Vec<Value> = if offset == 0 {
        ms.into_iter().map(|(m, n)| json!({"m": m, "n": n})).collect()
    } else {
        Vec::new()
    };
    Ok(json!({"total": total, "files": files, "query": query, "parts": [], "months": months}))
}

/// Labels of several spaces by name: one entry for each name (the first space's label, tagged), with the
/// files of all the labels of that name added up.
fn by_name(spaces: &[(u32, &Core)], each: impl Fn(&Core) -> Res<Vec<Value>>) -> Res<Vec<Value>> {
    let mut out: Vec<Value> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut first_error = None;
    let mut ran = 0;
    for (num, core) in spaces {
        let list = match each(core) {
            Ok(l) => {
                ran += 1;
                l
            }
            Err(e) => {
                first_error.get_or_insert(e);
                continue;
            }
        };
        for mut v in list {
            let name = skrynia_slices::fold(v["name"].as_str().unwrap_or_default());
            match at.get(&name) {
                Some(&i) => {
                    for k in ["files", "proposed"] {
                        let sum = out[i][k].as_i64().unwrap_or(0) + v[k].as_i64().unwrap_or(0);
                        if out[i].get(k).is_some() {
                            out[i][k] = json!(sum);
                        }
                    }
                }
                None => {
                    tag(&mut v, *num);
                    at.insert(name, out.len());
                    out.push(v);
                }
            }
        }
    }
    if ran == 0 {
        if let Some(e) = first_error {
            return Err(e);
        }
    }
    Ok(out)
}

/// The search field's suggestions over several spaces (labels and folders by name).
pub fn suggest(spaces: &[(u32, &Core)], text: &str, branch: Option<&str>, limit: usize) -> Res<Vec<Value>> {
    let mut v = by_name(spaces, |c| slices::suggest(c, text, branch, limit))?;
    v.truncate(limit.max(1) * 2);
    Ok(v)
}

/// Every label of several spaces by name, most files first.
pub fn labels(spaces: &[(u32, &Core)]) -> Res<Vec<Value>> {
    let mut v = by_name(spaces, slices::all)?;
    v.sort_by(|a, b| {
        let files = |x: &Value| x["files"].as_i64().unwrap_or(0);
        files(b).cmp(&files(a))
    });
    Ok(v)
}

/// The overview of several spaces: the counts added up (the data folder is the first space's).
pub fn overview(spaces: &[(u32, &Core)]) -> Res<Value> {
    let mut out: Option<Value> = None;
    for (_, core) in spaces {
        let o = crate::browse::overview(core)?;
        match out.as_mut() {
            None => out = Some(o),
            Some(sum) => {
                for k in ["files", "trashed", "suggestions"] {
                    sum[k] = json!(sum[k].as_i64().unwrap_or(0) + o[k].as_i64().unwrap_or(0));
                }
                for key in ["kinds", "waiting"] {
                    let mut m: Map<String, Value> = sum[key].as_object().cloned().unwrap_or_default();
                    if let Some(add) = o[key].as_object() {
                        for (name, n) in add {
                            let was = m.get(name).and_then(Value::as_i64).unwrap_or(0);
                            m.insert(name.clone(), json!(was + n.as_i64().unwrap_or(0)));
                        }
                    }
                    sum[key] = Value::Object(m);
                }
            }
        }
    }
    out.ok_or_else(|| "спершу відкрий архів".to_string())
}
