//! Memberships that follow the user's directed label links (Python `checks.derive`): «Вуді» on a file
//! also puts «Сумки» there when the user said «Вуді» is part of «Сумки». Each such membership keeps the
//! labels it came from; the user's own «точно ні» stops it.

use std::collections::{BTreeMap, HashSet};

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use skrynia_store::labels::{assign, unassign, Assign};

use crate::Result;

pub const DERIVED: &str = "label-link";

/// Bring derived memberships up to date for `files` (all files when `None`). Returns files changed.
pub fn derive(con: &Connection, files: Option<&[String]>) -> Result<usize> {
    let list = files.map(|f| skrynia_store::dumps(&json!(f)));
    let mut wanted: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    {
        let mut st = con.prepare(
            "WITH RECURSIVE related(file_id,source,target) AS (
                SELECT file_id,label_id,label_id FROM trusted_label_statements WHERE user_id=1 AND value>0
                  AND (?1 IS NULL OR file_id IN (SELECT value FROM json_each(?1)))
                UNION
                SELECT r.file_id,r.source,k.to_id FROM related r JOIN label_links k ON k.from_id=r.target
                WHERE k.direction='from_to' AND k.strength>0
                  AND NOT EXISTS (SELECT 1 FROM trusted_label_statements veto
                                  WHERE veto.user_id=1 AND veto.file_id=r.file_id AND veto.label_id=k.to_id AND veto.value<0)
            )
            SELECT r.file_id,r.target,json_group_array(DISTINCT r.source)
            FROM related r
            JOIN labels l ON l.id=r.target JOIN files f ON f.id=r.file_id
            WHERE r.target<>r.source AND l.service=0 AND l.role IS NOT NULL AND f.trashed_at IS NULL
              AND NOT EXISTS (SELECT 1 FROM trusted_label_statements veto
                              WHERE veto.user_id=1 AND veto.file_id=r.file_id AND veto.label_id=r.target AND veto.value<0)
            GROUP BY r.file_id,r.target ORDER BY r.file_id,r.target",
        )?;
        let mut rows = st.query([&list])?;
        while let Some(r) = rows.next()? {
            let roots: String = r.get(2)?;
            let mut roots: Vec<String> = serde_json::from_str(&roots).unwrap_or_default();
            roots.sort();
            wanted.insert((r.get(0)?, r.get(1)?), roots);
        }
    }
    let mut old: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    {
        let mut st = con.prepare(
            "SELECT file_id,label_id,value FROM label_statements WHERE model=?1 AND source='model'
             AND (?2 IS NULL OR file_id IN (SELECT value FROM json_each(?2)))",
        )?;
        let mut rows = st.query(params![DERIVED, list])?;
        while let Some(r) = rows.next()? {
            let value: Option<String> = r.get(2)?;
            let from = value
                .and_then(|v| serde_json::from_str::<Value>(&v).ok())
                .and_then(|v| serde_json::from_value::<Vec<String>>(v["from"].clone()).ok())
                .unwrap_or_default();
            old.insert((r.get(0)?, r.get(1)?), from);
        }
    }
    let mut changed = HashSet::new();
    for key in old.keys() {
        if !wanted.contains_key(key) {
            unassign(con, &key.0, &key.1, "model", DERIVED)?;
            changed.insert(key.0.clone());
        }
    }
    for (key, roots) in &wanted {
        if old.get(key) != Some(roots) {
            assign(
                con,
                &key.0,
                &key.1,
                "model",
                &Assign {
                    model: DERIVED,
                    value: Some(json!({"from": roots})),
                    confidence: 0.9,
                    ..Default::default()
                },
            )?;
            changed.insert(key.0.clone());
        }
    }
    for fid in &changed {
        crate::reindex(con, fid)?;
    }
    Ok(changed.len())
}
