//! The change journal and references to labels by old integer ids (`db.log`, `label_schema.resolve_legacy`).

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{Map, Value};

use crate::{dumps, now, require_write, Result};

/// A label id in the UUID form the archive uses (lower-case hex).
pub fn is_uuid_text(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(c),
        })
}

/// Python's `str(value)` for the values a journal entry id can take.
fn py_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        other => other.to_string(),
    }
}

fn legacy_key(value: &Value) -> Option<i64> {
    let digits = match value {
        Value::Number(n) => n.as_i64()?.to_string(),
        Value::String(s) => s.clone(),
        _ => return None,
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<i64>().ok().filter(|k| *k > 0)
}

/// Resolve label references to UUIDs, keeping old integer ids resolvable even after a label is gone:
/// an unknown old id gets a new UUID recorded in `label_identifiers`.
pub fn resolve_legacy(con: &Connection, ids: &[Value]) -> Result<Vec<String>> {
    let mut result = Vec::new();
    let mut seen_text = std::collections::HashSet::new();
    let mut seen_key = std::collections::HashSet::new();
    for item in ids {
        if let Value::String(s) = item {
            if is_uuid_text(s) {
                if seen_text.insert(s.clone()) {
                    result.push(s.clone());
                }
                continue;
            }
        }
        let Some(key) = legacy_key(item) else {
            continue;
        };
        if !seen_key.insert(key) {
            continue;
        }
        let known: Option<String> = con
            .query_row(
                "SELECT id FROM label_identifiers WHERE legacy_id=?",
                [key],
                |r| r.get(0),
            )
            .optional()?;
        let id = match known {
            Some(id) => id,
            None => {
                require_write(con)?;
                let id = uuid::Uuid::new_v4().to_string();
                con.execute(
                    "INSERT INTO label_identifiers VALUES(?,?)",
                    params![key, id],
                )?;
                id
            }
        };
        result.push(id);
    }
    Ok(result)
}

/// The labels a journal entry refers to (`label_schema.journal_refs`).
pub fn journal_refs(
    con: &Connection,
    entity: &str,
    entity_id: &Value,
    action: &str,
    data: &Map<String, Value>,
) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    if entity == "label" {
        ids.push(entity_id.clone());
    }
    for key in ["label", "ціле", "з", "дублі"] {
        ids.push(data.get(key).cloned().unwrap_or(Value::Null));
    }
    if action == "adopt" {
        ids.push(data.get("from").cloned().unwrap_or(Value::Null));
    }
    if action == "merge-auto" {
        let src = data
            .get("src")
            .and_then(Value::as_object)
            .and_then(|o| o.get("id"))
            .cloned();
        ids.push(src.unwrap_or(Value::Null));
    }
    resolve_legacy(con, &ids)
}

/// Record a change in the journal (`db.log`).
pub fn log(
    con: &Connection,
    action: &str,
    entity: &str,
    entity_id: &Value,
    data: Option<&Map<String, Value>>,
    batch_id: Option<i64>,
    user_id: Option<i64>,
) -> Result<()> {
    require_write(con)?;
    let empty = Map::new();
    let data = data.unwrap_or(&empty);
    let refs = journal_refs(con, entity, entity_id, action, data)?;
    con.execute(
        "INSERT INTO journal(at,user_id,batch_id,action,entity,entity_id,data,label_refs)
         VALUES(?,?,?,?,?,?,?,?)",
        params![
            now(),
            user_id,
            batch_id,
            action,
            entity,
            py_str(entity_id),
            dumps(&Value::Object(data.clone())),
            dumps(&Value::from(refs))
        ],
    )?;
    Ok(())
}
