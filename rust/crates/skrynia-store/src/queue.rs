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
