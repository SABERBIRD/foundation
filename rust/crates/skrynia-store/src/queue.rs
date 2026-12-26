//! The background task queue and processing results (`db.enqueue`, `db.save_result`, `db.get_result`).

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use crate::labels::id_or_zero;
use crate::{dumps, now, require_write, Result};

/// Queue a task; queueing it again re-queues it and keeps the more urgent priority (smaller = sooner).
pub fn enqueue(
    con: &Connection,
    kind: &str,
    file_id: &str,
    label: Option<&str>,
    priority: i64,
) -> Result<()> {
    require_write(con)?;
    con.execute(
        "INSERT INTO tasks(kind, file_id, label_id, priority, created_at) VALUES(?,?,?,?,?)
         ON CONFLICT(kind, file_id, label_id) DO UPDATE SET state='queued', priority=MIN(priority, excluded.priority)",
        params![kind, file_id, id_or_zero(label), priority, now()],
    )?;
    Ok(())
}

/// How a processing result was produced.
#[derive(Debug, Clone)]
pub struct ResultMeta<'a> {
    pub version: i64,
    /// `ok`, `degraded` or `error`.
    pub status: &'a str,
    pub params: Option<Value>,
}

impl Default for ResultMeta<'_> {
    fn default() -> Self {
        Self {
            version: 1,
            status: "ok",
            params: None,
        }
    }
}

/// Store the result of one processing step for a file, by one reader or model.
pub fn save_result(
    con: &Connection,
    file_id: &str,
    step: &str,
    model: &str,
    data: &Value,
    meta: &ResultMeta,
) -> Result<()> {
    require_write(con)?;
    let params_json = meta
        .params
        .clone()
        .unwrap_or_else(|| Value::Object(Default::default()));
    con.execute(
        "INSERT OR REPLACE INTO results(file_id, step, model, version, status, params, data, created_at)
         VALUES(?,?,?,?,?,?,?,?)",
        params![file_id, step, model, meta.version, meta.status, dumps(&params_json), dumps(data), now()],
    )?;
    Ok(())
}

/// The newest result of a step for a file.
pub fn get_result(con: &Connection, file_id: &str, step: &str) -> Result<Option<Value>> {
    let text: Option<String> = con
        .query_row(
            "SELECT data FROM results WHERE file_id=? AND step=? ORDER BY created_at DESC LIMIT 1",
            params![file_id, step],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match text {
        Some(t) => Some(serde_json::from_str(&t)?),
        None => None,
    })
}

/// A task of the queue, as the background jobs see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: i64,
    pub file_id: String,
}

/// The queued tasks of one kind, most urgent first (read only; any connection).
pub fn queued(con: &Connection, kind: &str) -> Result<Vec<Task>> {
    let mut st = con.prepare(
        "SELECT id, file_id FROM tasks WHERE state='queued' AND kind=? ORDER BY priority, id",
    )?;
    let rows = st
        .query_map([kind], |r| {
            Ok(Task {
                id: r.get(0)?,
                file_id: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Tasks left running for more than ten minutes (a job that died) go back to the queue, as the Python
/// queue does.
pub fn requeue_stale(con: &Connection) -> Result<usize> {
    require_write(con)?;
    Ok(con.execute(
        "UPDATE tasks SET state='queued' WHERE state='running'
         AND julianday(started_at) < julianday('now') - 10.0/1440",
        [],
    )?)
}

/// When an archive is opened, no work of this program is running yet, so every task still marked as
/// running was cut off (the window was closed in the middle of it): it goes back to the queue at once.
pub fn requeue_interrupted(con: &Connection) -> Result<usize> {
    require_write(con)?;
    Ok(con.execute("UPDATE tasks SET state='queued' WHERE state='running'", [])?)
}

/// Take a queued task to work on it; false when another worker took it first or it is gone.
pub fn start(con: &Connection, id: i64) -> Result<bool> {
    require_write(con)?;
    Ok(con.execute(
        "UPDATE tasks SET state='running', started_at=? WHERE id=? AND state='queued'",
        params![now(), id],
    )? == 1)
}

/// The task is done.
pub fn finish(con: &Connection, id: i64) -> Result<()> {
    require_write(con)?;
    con.execute(
        "UPDATE tasks SET state='done', done_at=?, attempts=attempts+1 WHERE id=?",
        params![now(), id],
    )?;
    Ok(())
}

/// The task failed; the error is kept for the user to see.
pub fn fail(con: &Connection, id: i64, error: &str) -> Result<()> {
    require_write(con)?;
    con.execute(
        "UPDATE tasks SET state='error', error=?, attempts=attempts+1 WHERE id=?",
        params![error, id],
    )?;
    Ok(())
}

/// Put a task back in the queue untouched (it was stopped, or what it needs is not installed yet).
pub fn release(con: &Connection, id: i64) -> Result<()> {
    require_write(con)?;
    con.execute(
        "UPDATE tasks SET state='queued' WHERE id=? AND state='running'",
        [id],
    )?;
    Ok(())
}
