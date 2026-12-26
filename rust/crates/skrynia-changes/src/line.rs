//! One line of a journal: an entry or the header of a part (docs/journal.md, section 3).
//!
//! A line ends with `x`, the start of the SHA-256 of the previous line's `x` and the line without it, so a
//! line that is cut off, damaged, missing or changed is seen when the file is read.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

/// The version of the format this core writes.
pub const VERSION: i64 = 1;

/// The fields of a thing.
pub type Fields = Map<String, Value>;
/// How far each device's journal had been read: the device's short id → the number of its last entry.
pub type Seen = BTreeMap<String, i64>;

/// The two parts of a journal (docs/journal.md, section 3): what the space holds, and what this user entered.
pub const FILES: &str = "files";
pub const OWN: &str = "own";
pub const LANES: [&str; 2] = [FILES, OWN];

/// Which part of the journal a kind of thing is written in. A kind this version does not know is his own:
/// what may go to other people is only ever named here.
pub fn lane_of(kind: &str) -> &'static str {
    match kind {
        "item" | "space" => FILES,
        _ => OWN,
    }
}

/// The start of the SHA-256 of some words.
pub fn hash(words: &[&str]) -> String {
    let mut h = Sha256::new();
    for w in words {
        h.update(w.as_bytes());
        h.update([0]);
    }
    h.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// The fields that changed; `null` takes a field away.
    Set(Fields),
    /// The thing is gone.
    Del,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub n: i64,
    pub c: i64,
    pub t: String,
    /// The user; `None` when nobody did it in Скриня.
    pub by: Option<String>,
    /// Скриня did it itself to join two journals.
    pub auto: bool,
    /// What the device had read of the others, when that grew since its last entry.
    pub seen: Seen,
    pub on: String,
    pub ids: Vec<String>,
    pub what: What,
}

const TAIL: usize = 6 + 16 + 2;

/// `body` (a JSON object) closed with its `x`.
fn close(before: &str, body: &str) -> (String, String) {
    let x = hash(&[before, body]);
    (format!("{},\"x\":\"{x}\"}}", &body[..body.len() - 1]), x)
}

/// A line without its `x`, and the `x`, when the line is whole and follows `before`.
fn open(before: &str, line: &str) -> Option<(Value, String)> {
    let cut = line.len().checked_sub(TAIL)?;
    if !line.is_char_boundary(cut) || !line[cut..].starts_with(",\"x\":\"") || !line.ends_with("\"}") {
        return None;
    }
    let x = &line[cut + 6..line.len() - 2];
    let body = format!("{}}}", &line[..cut]);
    if hash(&[before, &body]) != x {
        return None;
    }
    Some((serde_json::from_str(&body).ok()?, x.to_owned()))
}

fn seen_json(s: &Seen) -> Value {
    Value::Object(s.iter().map(|(k, v)| (k.clone(), json!(v))).collect())
}

/// A `seen` read back.
pub fn seen_of(v: &Value) -> Seen {
    v.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), v.as_i64()?)))
        .collect()
}

impl Entry {
    /// The line and its `x`.
    pub fn line(&self, before: &str) -> (String, String) {
        let mut m = Map::new();
        m.insert("n".into(), json!(self.n));
        m.insert("c".into(), json!(self.c));
        m.insert("t".into(), json!(self.t));
        m.insert("by".into(), json!(self.by));
        if self.auto {
            m.insert("auto".into(), json!(true));
        }
        if !self.seen.is_empty() {
            m.insert("seen".into(), seen_json(&self.seen));
        }
        m.insert("on".into(), json!(self.on));
        if self.ids.len() == 1 {
            m.insert("id".into(), json!(self.ids[0]));
        } else {
            m.insert("ids".into(), json!(self.ids));
        }
        match &self.what {
            What::Set(f) => m.insert("set".into(), Value::Object(f.clone())),
            What::Del => m.insert("del".into(), json!(true)),
        };
        close(before, &skrynia_store::dumps(&Value::Object(m)))
    }

    /// The entry of a line that follows the line ending with `before`; `None` when the line is not whole.
    pub fn read(before: &str, line: &str) -> Option<(Entry, String)> {
        let (v, x) = open(before, line)?;
        let ids = match (&v["id"], &v["ids"]) {
            (Value::String(id), _) => vec![id.clone()],
            (_, Value::Array(a)) => a.iter().filter_map(|i| i.as_str().map(str::to_owned)).collect(),
            _ => Vec::new(),
        };
        let what = match (&v["del"], &v["set"]) {
            (Value::Bool(true), _) => What::Del,
            (_, Value::Object(f)) => What::Set(f.clone()),
            _ => What::Set(Fields::new()),
        };
        let e = Entry {
            n: v["n"].as_i64()?,
            c: v["c"].as_i64()?,
            t: v["t"].as_str().unwrap_or_default().to_owned(),
            by: v["by"].as_str().map(str::to_owned),
            auto: v["auto"].as_bool().unwrap_or(false),
            seen: seen_of(&v["seen"]),
            on: v["on"].as_str()?.to_owned(),
            ids,
            what,
        };
        Some((e, x))
    }
}

/// The header of one part of a journal.
#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    pub v: i64,
    pub lane: String,
    /// The writer's full id; its first eight characters are its short id.
    pub writer: String,
    pub user: String,
    /// The computer's name.
    pub name: String,
    pub part: i64,
    /// The number of the last entry of the part before.
    pub after: i64,
}

impl Header {
    /// `before` is the `x` of the last entry of the part before (empty for the first part).
    pub fn line(&self, before: &str) -> String {
        let m = json!({
            "skrynia": "journal", "v": self.v, "lane": self.lane, "writer": self.writer, "user": self.user,
            "name": self.name, "part": self.part, "after": self.after, "from": before,
        });
        close("", &skrynia_store::dumps(&m)).0
    }

    /// The header and the `x` its first entry follows.
    pub fn read(line: &str) -> Option<(Header, String)> {
        let (v, _) = open("", line)?;
        if v["skrynia"] != "journal" {
            return None;
        }
        let s = |k: &str| v[k].as_str().map(str::to_owned);
        Some((
            Header {
                v: v["v"].as_i64()?,
                lane: s("lane")?,
                writer: s("writer")?,
                user: s("user").unwrap_or_default(),
                name: s("name").unwrap_or_default(),
                part: v["part"].as_i64()?,
                after: v["after"].as_i64()?,
            },
            s("from").unwrap_or_default(),
        ))
    }
}

/// The short id of a writer.
pub fn short(writer: &str) -> &str {
    writer.get(..8).unwrap_or(writer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Entry {
        Entry {
            n: 3,
            c: 9,
            t: "2026-12-24T17:31:02+02:00".into(),
            by: Some("u".into()),
            auto: false,
            seen: [("c81d0000".to_owned(), 41)].into(),
            on: "mark".into(),
            ids: vec!["a|b".into(), "a|c".into()],
            what: What::Set(json!({"yes": true, "x": "лапки \" і \\"}).as_object().unwrap().clone()),
        }
    }

    #[test]
    fn a_line_reads_back_and_shows_any_damage() {
        let (line, x) = entry().line("before");
        assert_eq!(Entry::read("before", &line), Some((entry(), x)));
        assert_eq!(Entry::read("other", &line), None, "it follows another line");
        assert_eq!(Entry::read("before", &line[..line.len() - 1]), None, "cut off");
        assert_eq!(Entry::read("before", &line.replace("true", "null")), None, "changed");
        assert_eq!(Entry::read("before", &"\0".repeat(200)), None);
        assert_eq!(Entry::read("before", ""), None);
        let mut gone = entry();
        gone.what = What::Del;
        gone.ids.truncate(1);
        gone.by = None;
        let (line, _) = gone.line("");
        assert_eq!(Entry::read("", &line).unwrap().0, gone);
    }

    #[test]
    fn a_header_reads_back() {
        let h = Header {
            v: 1,
            lane: OWN.into(),
            writer: "1f3c9a2e-0000".into(),
            user: "u".into(),
            name: "ПК".into(),
            part: 2,
            after: 500,
        };
        let line = h.line("abc");
        assert_eq!(Header::read(&line), Some((h, "abc".into())));
        assert_eq!(Header::read(&line.replace("500", "501")), None);
    }

    #[test]
    fn only_named_kinds_leave_his_part() {
        assert_eq!(lane_of("item"), FILES);
        for k in ["label", "mark", "fact", "origin", "answer", "doc", "batch", "something-new"] {
            assert_eq!(lane_of(k), OWN);
        }
    }
}
