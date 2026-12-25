//! Folders as the places files came from (`origins.rel`), and «Забути цю папку» (Python `folders`).
//!
//! Forgetting a folder removes only the placements of files in it and below it; the files and their
//! other places stay. A file that lay only there goes to the bin, as always. The removed rows are kept
//! in the journal, so the action can be undone exactly (Журнал → «Повернути»).

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{params, types::Value as Sql, Connection};
use serde_json::{json, Map, Value};
use skrynia_store::queue::enqueue;

use crate::{log, refuse, Result};

const UNDER: &str = "(rel = ?1 OR substr(rel, 1, ?2) = ?3)";

fn under(prefix: &str) -> [Sql; 3] {
    [
        Sql::Text(prefix.to_owned()),
        Sql::Integer(prefix.chars().count() as i64 + 1),
        Sql::Text(format!("{prefix}/")),
    ]
}

/// Direct subfolders of `prefix` ("" = the import roots) with the number of placements below each.
pub fn children(con: &Connection, prefix: &str) -> Result<Vec<(String, usize)>> {
    let rels: Vec<String> = if prefix.is_empty() {
        con.prepare("SELECT rel FROM origins")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    } else {
        con.prepare(&format!("SELECT rel FROM origins WHERE {UNDER}"))?
            .query_map(rusqlite::params_from_iter(under(prefix)), |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?
    };
    let cut = if prefix.is_empty() {
        0
    } else {
        prefix.chars().count() + 1
    };
    let mut out: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for rel in rels {
        let rest: String = rel.chars().skip(cut).collect();
        if let Some((name, _)) = rest.split_once('/') {
            out.entry(name.to_lowercase())
                .or_insert_with(|| (name.to_owned(), 0))
                .1 += 1;
        }
    }
    Ok(out.into_values().collect())
}

/// What forgetting would do.
#[derive(Debug, Clone, Default)]
pub struct Summary {
    /// Placements removed.
    pub placements: usize,
    pub files: usize,
    /// Files with no other place: they go to the bin.
    pub only_here: Vec<String>,
    /// Files that keep another place.
    pub keep: usize,
    /// Files lying directly in this folder.
    pub direct: usize,
}

pub fn summary(con: &Connection, prefix: &str) -> Result<Summary> {
    let fids: BTreeSet<String>;
    let placements: usize;
    {
        let rows: Vec<String> = con
            .prepare(&format!("SELECT file_id FROM origins WHERE {UNDER}"))?
            .query_map(rusqlite::params_from_iter(under(prefix)), |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        placements = rows.len();
        fids = rows.into_iter().collect();
    }
    let mut alone = Vec::new();
    let mut st = con.prepare(&format!(
        "SELECT 1 FROM origins WHERE file_id=?4 AND NOT {UNDER} LIMIT 1"
    ))?;
    for f in &fids {
        let [a, b, c] = under(prefix);
        let other = st.exists(params![a, b, c, f])?;
        if !other {
            alone.push(f.clone());
        }
    }
    let direct = if prefix.is_empty() {
        0
    } else {
        let n = prefix.chars().count() as i64;
        con.query_row(
            "SELECT COUNT(*) FROM origins WHERE substr(rel,1,?)=? AND instr(substr(rel,?),'/')=0",
            params![n + 1, format!("{prefix}/"), n + 2],
            |r| r.get::<_, i64>(0),
        )? as usize
    };
    Ok(Summary {
        placements,
        files: fids.len(),
        keep: fids.len() - alone.len(),
        only_here: alone,
        direct,
    })
}

const COLUMNS: [&str; 9] = [
    "id",
    "file_id",
    "batch_id",
    "path",
    "rel",
    "mtime",
    "ctime",
    "parent_file_id",
    "seen_at",
];

fn to_json(v: Sql) -> Value {
    match v {
        Sql::Null => Value::Null,
        Sql::Integer(i) => json!(i),
        Sql::Real(f) => json!(f),
        Sql::Text(s) => json!(s),
        Sql::Blob(_) => Value::Null,
    }
}

/// Remove the placements under `prefix`; files with no place left go to the bin. Returns the journal id.
pub fn forget(con: &Connection, prefix: &str) -> Result<i64> {
    let prefix = prefix.trim_matches('/');
    if prefix.is_empty() {
        return refuse("Вибери папку.");
    }
    let s = summary(con, prefix)?;
    let rows: Vec<Map<String, Value>> = con
        .prepare(&format!(
            "SELECT {} FROM origins WHERE {UNDER}",
            COLUMNS.join(",")
        ))?
        .query_map(rusqlite::params_from_iter(under(prefix)), |r| {
            let mut m = Map::new();
            for (k, c) in COLUMNS.iter().enumerate() {
                m.insert((*c).to_owned(), to_json(r.get::<_, Sql>(k)?));
            }
            Ok(m)
        })?
        .collect::<rusqlite::Result<_>>()?;
    con.execute(
        &format!("DELETE FROM origins WHERE {UNDER}"),
        rusqlite::params_from_iter(under(prefix)),
    )?;
    let now = skrynia_store::now();
    let mut trashed = Vec::new();
    for f in &s.only_here {
        let n = con.execute(
            "UPDATE files SET trashed_at=? WHERE id=? AND trashed_at IS NULL",
            params![now, f],
        )?;
        if n > 0 {
            trashed.push(f.clone());
        }
    }
    let alone: BTreeSet<&String> = s.only_here.iter().collect();
    let all: BTreeSet<&str> = rows.iter().filter_map(|r| r["file_id"].as_str()).collect();
    for f in all {
        if !alone.contains(&f.to_owned()) {
            enqueue(con, "parse", f, None, 5)?;
        }
    }
    enqueue(con, "regroup", "", None, 40)?;
    con.execute("DELETE FROM meta WHERE key='fusion_events'", [])?;
    log(
        con,
        "forget-folder",
        "folder",
        prefix,
        json!({"rows": rows, "trashed": trashed}),
    )?;
    Ok(con.query_row("SELECT MAX(id) FROM journal", [], |r| r.get(0))?)
}

/// Undo `forget` from its journal data. Returns how many placements were already back.
pub fn unforget(con: &Connection, data: &Value) -> Result<i64> {
    let mut skipped = 0;
    for r in data["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        let cols: Vec<&str> = COLUMNS
            .iter()
            .copied()
            .filter(|c| r.contains_key(*c))
            .collect();
        let values: Vec<Sql> = cols
            .iter()
            .map(|c| match &r[*c] {
                Value::Null => Sql::Null,
                Value::Number(n) if n.is_i64() => Sql::Integer(n.as_i64().unwrap_or(0)),
                Value::Number(n) => Sql::Real(n.as_f64().unwrap_or(0.0)),
                Value::String(s) => Sql::Text(s.clone()),
                other => Sql::Text(other.to_string()),
            })
            .collect();
        let sql = format!(
            "INSERT OR IGNORE INTO origins({}) VALUES({})",
            cols.join(","),
            vec!["?"; cols.len()].join(",")
        );
        if con.execute(&sql, rusqlite::params_from_iter(values))? == 0 {
            skipped += 1;
        }
        if let Some(f) = r.get("file_id").and_then(Value::as_str) {
            enqueue(con, "parse", f, None, 5)?;
        }
    }
    for f in data["trashed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        con.execute(
            "UPDATE files SET trashed_at=NULL WHERE id=? AND json_extract(extra,'$.gone') IS NULL",
            [f],
        )?;
    }
    enqueue(con, "regroup", "", None, 40)?;
    con.execute("DELETE FROM meta WHERE key='fusion_events'", [])?;
    Ok(skipped)
}

/// 'a/b/c.jpg' → [('a','a'), ('b','a/b')]: each folder level of a placement with its prefix.
pub fn crumbs(rel: &str) -> Vec<(String, String)> {
    let parts: Vec<&str> = rel.split('/').collect();
    let dirs = &parts[..parts.len().saturating_sub(1)];
    (0..dirs.len())
        .map(|k| (dirs[k].to_owned(), dirs[..=k].join("/")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{archive, count};

    #[test]
    fn forget_and_back() {
        let (_d, mut a, ids) = archive(3);
        a.write(|con| {
            con.execute(
                "INSERT INTO origins(file_id,path,rel,seen_at) VALUES(?,'C:/y/1.jpg','Інше/1.jpg','x')",
                [&ids[0]],
            )?;
            Ok(())
        })
        .unwrap();
        let con = a.connection();
        assert_eq!(
            children(con, "").unwrap(),
            vec![("Фото".into(), 3), ("Інше".into(), 1)]
        );
        assert_eq!(children(con, "Фото").unwrap(), vec![("Похід".into(), 3)]);
        let s = summary(con, "Фото/Похід").unwrap();
        assert_eq!(
            (s.placements, s.keep, s.only_here.len(), s.direct),
            (3, 1, 2, 3)
        );
        assert_eq!(
            crumbs("a/b/c.jpg"),
            vec![("a".into(), "a".into()), ("b".into(), "a/b".into())]
        );
        let jid = a.write(|con| Ok(forget(con, "Фото").unwrap())).unwrap();
        assert_eq!(
            count(
                a.connection(),
                "SELECT COUNT(*) FROM files WHERE trashed_at IS NOT NULL"
            ),
            2
        );
        a.write(|con| Ok(crate::actions::undo(con, None, jid).unwrap()))
            .unwrap();
        let con = a.connection();
        assert_eq!(
            count(
                con,
                "SELECT COUNT(*) FROM files WHERE trashed_at IS NOT NULL"
            ),
            0
        );
        assert_eq!(count(con, "SELECT COUNT(*) FROM origins"), 4);
    }
}
