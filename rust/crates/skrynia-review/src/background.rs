//! The archive's own grouping work, run by the window's background thread after files were read or the
//! user changed labels: duplicates, events from the graphs, «та сама річ», series, the four label
//! checks, label suggestions and derived labels. Every heavy computation reads on its own connection; only the short writes go
//! through the writer, on its background line, so the user's own changes always go first. Nothing here
//! confirms anything: all it writes are proposals.

use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use skrynia_graphs::{fusion, series, suggest};
use skrynia_store::{Archive, Priority, Writer};

use crate::{job, meta};

/// Whether the grouping should run: the user's changes asked for it, or files were read since.
pub fn wanted(con: &Connection) -> bool {
    con.query_row(
        "SELECT 1 FROM tasks WHERE kind IN ('regroup','recheck') AND state='queued' LIMIT 1",
        [],
        |_| Ok(()),
    )
    .is_ok()
}

/// Ask for a grouping run (after new files were read).
pub fn ask(writer: &Writer) -> skrynia_store::Result<()> {
    writer
        .submit(Priority::Background, |con| {
            skrynia_store::queue::enqueue(con, "regroup", "", None, 40)
        })
        .wait()
}

fn same_thing(reader: &Connection) -> skrynia_store::Result<Option<(Value, Vec<i64>)>> {
    let revision = suggest::thing_revision(reader)?;
    let cached = meta(reader, "fusion_same_thing")
        .ok()
        .flatten()
        .unwrap_or(json!({}));
    if cached.get("inputs") == Some(&json!(revision)) && cached.get("computed").is_some() {
        return Ok(None);
    }
    let mut result = fusion::review_same_thing(reader)?;
    let computed = skrynia_store::now();
    let mut previous: Vec<(std::collections::BTreeSet<String>, Value)> = Vec::new();
    for ids in cached["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
    {
        let Some(first) = ids.first().and_then(Value::as_str) else {
            continue;
        };
        let when = cached["found_at"]
            .get(first)
            .cloned()
            .or_else(|| cached.get("computed").cloned())
            .unwrap_or(json!(computed));
        previous.push((
            ids.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            when,
        ));
    }
    let mut found_at = Map::new();
    for ids in result["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
    {
        let set: std::collections::BTreeSet<String> = ids
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        if let Some(first) = ids.first().and_then(Value::as_str) {
            let when = previous
                .iter()
                .find(|p| p.0 == set)
                .map_or(json!(computed), |p| p.1.clone());
            found_at.insert(first.to_owned(), when);
        }
    }
    result["inputs"] = json!(revision);
    result["computed"] = json!(computed);
    result["found_at"] = Value::Object(found_at);
    Ok(Some((result, revision)))
}

/// One grouping run. `stop` ends it between its steps. Returns what each step did.
pub fn run(writer: &Writer, stop: &AtomicBool) -> skrynia_store::Result<Value> {
    let mut out = Map::new();
    // the requests this run answers (new ones made while it runs ask for the next run)
    writer
        .submit(Priority::Background, |con| {
            con.execute(
                "DELETE FROM tasks WHERE kind IN ('regroup','recheck') AND state='queued'",
                [],
            )?;
            Ok(())
        })
        .wait()?;
    let open = || Archive::reader(writer.path());
    let stopped = || stop.load(Ordering::SeqCst);

    let d = skrynia_import::dups::refresh(writer)?;
    out.insert(
        "duplicates".into(),
        json!({"groups": d.groups, "ask": d.ask}),
    );
    if stopped() {
        return Ok(Value::Object(out));
    }

    let res = crate::events::compute(&open()?)?;
    let events = writer
        .submit(Priority::Background, move |con| {
            job(crate::events::regroup(con, &res))
        })
        .wait()?
        .unwrap_or_else(|e| json!({"error": e}));
    out.insert("events".into(), events);
    if stopped() {
        return Ok(Value::Object(out));
    }

    if let Some((result, revision)) = same_thing(&open()?)? {
        let n = result["groups"].as_array().map_or(0, Vec::len);
        writer
            .submit(Priority::Background, move |con| {
                con.execute(
                    "INSERT OR REPLACE INTO meta(key,value) SELECT 'fusion_same_thing',? WHERE
                     (SELECT coalesce(max(id),0) FROM decisions)=? AND
                     coalesce((SELECT cast(value AS INTEGER) FROM meta WHERE key='fusion_outings_generation'),0)=?",
                    params![skrynia_store::dumps(&result), revision[0], revision[1]],
                )?;
                Ok(())
            })
            .wait()?;
        out.insert("same_thing".into(), json!(n));
    }
    if stopped() {
        return Ok(Value::Object(out));
    }

    let s = series::review(&open()?)?;
    let n = s["groups"].as_array().map_or(0, Vec::len);
    let stored = writer
        .submit(Priority::Background, move |con| series::store(con, &s))
        .wait()?;
    out.insert("series".into(), json!({"groups": n, "stored": stored}));
    if stopped() {
        return Ok(Value::Object(out));
    }

    // the four label checks: a missing label, an extra one, two labels to merge, one to split
    let checks = skrynia_graphs::labelcheck::review(&open()?)?;
    let n = writer
        .submit(Priority::Background, move |con| {
            skrynia_graphs::labelcheck::store(con, &checks)
        })
        .wait()?;
    out.insert("label_checks".into(), json!(n));
    if stopped() {
        return Ok(Value::Object(out));
    }

    let plan = suggest::plan(&open()?, &mut None)?;
    let published = writer
        .submit(Priority::Background, move |con| {
            let p = suggest::publish(con, &plan)?;
            let derived = job(crate::derive::derive(con, None))?.unwrap_or(0);
            Ok((matches!(p, suggest::Published::Done { .. }), derived))
        })
        .wait()?;
    out.insert(
        "suggestions".into(),
        json!({"published": published.0, "derived": published.1}),
    );
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{archive, count};
    use rusqlite::Connection;

    #[test]
    fn runs_every_step_and_clears_the_ask() {
        let (_d, a, _ids) = archive(6);
        let path = a.path().to_path_buf();
        let writer = Writer::start(a);
        ask(&writer).unwrap();
        let con = Connection::open(&path).unwrap();
        assert!(wanted(&con));
        let out = run(&writer, &AtomicBool::new(false)).unwrap();
        assert!(out.is_object(), "{out}");
        assert!(!wanted(&con));
        assert!(count(&con, "SELECT COUNT(*) FROM meta WHERE key='fusion_events'") == 1);
        // A stop before the first step leaves the work for later.
        ask(&writer).unwrap();
        let stop = AtomicBool::new(true);
        let _ = run(&writer, &stop);
        writer.close();
    }
}
