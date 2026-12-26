//! What the user decided and what the archive had shown him when he decided (Python `decisions`).
//!
//! Each decision keeps the label as it was, every statement on the file before the change, and the
//! proposals that were on screen in this window session. Answers to shown proposals are what the label
//! trust learns from (`suggest::feedback`).

use indexmap::IndexMap;
use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::{meta, Result};

/// Remember that a proposal was put in front of the user in this session (`decisions.show`).
pub fn show(
    con: &Connection,
    session: Option<&str>,
    files: &[String],
    labels: &[String],
    kind: &str,
    confidence: Option<f64>,
    details: &Map<String, Value>,
) -> Result<()> {
    let Some(session) = session else {
        return Ok(());
    };
    let target = skrynia_store::dumps(&json!([files, labels, kind]));
    let mut evidence = Map::new();
    evidence.insert("files".into(), json!(files));
    evidence.insert("labels".into(), json!(labels));
    evidence.insert("kind".into(), json!(kind));
    evidence.insert("confidence".into(), json!(confidence));
    for (k, v) in details {
        evidence.insert(k.clone(), v.clone());
    }
    con.execute(
        "INSERT INTO decision_proposals(session, target, evidence) VALUES(?,?,?)
         ON CONFLICT(session, target) DO UPDATE SET evidence=excluded.evidence, answered=0
         WHERE coalesce(json_extract(decision_proposals.evidence,'$.learning'),0)=0",
        params![
            session,
            target,
            skrynia_store::dumps(&Value::Object(evidence))
        ],
    )?;
    Ok(())
}

/// Records decisions in one write (`decisions.Capture`).
pub struct Capture<'c> {
    con: &'c Connection,
    session: Option<String>,
    pending: IndexMap<String, Value>,
    versions: Option<Value>,
}

impl<'c> Capture<'c> {
    pub fn new(con: &'c Connection, session: Option<&str>) -> Result<Self> {
        let mut pending = IndexMap::new();
        if let Some(s) = session {
            let mut st = con.prepare(
                "SELECT target, evidence FROM decision_proposals WHERE session=? AND answered=0",
            )?;
            let mut rows = st.query([s])?;
            while let Some(r) = rows.next()? {
                let ev: String = r.get(1)?;
                pending.insert(r.get(0)?, serde_json::from_str(&ev).unwrap_or(Value::Null));
            }
        }
        Ok(Capture {
            con,
            session: session.map(str::to_owned),
            pending,
            versions: None,
        })
    }

    /// The versions of what scored the proposals: the fused graphs' weights and the picture model.
    fn versions(&mut self) -> Result<Value> {
        if let Some(v) = &self.versions {
            return Ok(v.clone());
        }
        let fusion = meta(self.con, "fusion_events")?.unwrap_or(Value::Null);
        let weights = json!({"weights": fusion.get("weights"), "params": fusion.get("params"),
                             "prior": fusion.get("prior")});
        let hash = fusion.get("weights").filter(|w| !w.is_null()).map(|_| {
            let digest = Sha256::digest(skrynia_store::dumps(&weights).as_bytes());
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        });
        let v = json!({"fusion": hash, "clip": skrynia_graphs::facts::clip_model_name()});
        self.versions = Some(v.clone());
        Ok(v)
    }

    fn file_evidence(&self, fid: &str, lid: &str, label_type: &str) -> Result<Value> {
        let mut st = self.con.prepare(
            "SELECT source, model, sign, confidence, value, attribution, statement_source FROM label_statements
             WHERE file_id=? AND (label_id=? OR (source='model' AND json_extract(value,'$.мітка')=?))
             ORDER BY confidence DESC, source, model",
        )?;
        let rows: Vec<Value> = st
            .query_map(params![fid, lid, lid], |r| {
                Ok(json!({"source": r.get::<_, String>(0)?, "model": r.get::<_, String>(1)?,
                          "sign": r.get::<_, i64>(2)?, "confidence": r.get::<_, f64>(3)?,
                          "value": r.get::<_, Option<String>>(4)?, "attribution": r.get::<_, String>(5)?,
                          "statement_source": r.get::<_, Option<String>>(6)?}))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let archive: Vec<Value> = rows
            .iter()
            .filter(|r| r["source"] == "model")
            .cloned()
            .collect();
        let mut ev = json!({"file": fid, "label": lid, "before": rows,
                            "confidence": archive.first().map(|a| a["confidence"].clone()),
                            "contributions": archive});
        if label_type == "event" {
            // the Python side explained each event member by the fused graphs; the Rust window keeps
            // the statements only (the graph weights are in `versions`)
            ev["graphs"] = json!({"pairs": 0, "reason": "not explained in the Rust window"});
        }
        Ok(ev)
    }

    /// Record one decision; answers a proposal shown in this session with the same files, labels and
    /// kind (a «set» that answers one becomes «confirm»). Returns the action as recorded.
    pub fn record(
        &mut self,
        action: &str,
        files: &[String],
        labels: &[String],
        details: Value,
        proposal_kind: Option<&str>,
    ) -> Result<String> {
        let mut snapshots = Vec::new();
        let mut evidence = Vec::new();
        for lid in labels {
            let label: Option<(String, String, String)> =
                rusqlite::OptionalExtension::optional(self.con.query_row(
                    "SELECT type, name, extra FROM label_details WHERE id=?",
                    [lid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                ))?;
            if let Some((kind, name, extra)) = label {
                let mut snap = json!({"id": lid, "type": kind, "name": name, "extra": extra});
                if files.is_empty() {
                    let mut st = self.con.prepare(
                        "SELECT file_id, source, model, sign, confidence FROM label_statements
                         WHERE label_id=? ORDER BY file_id, source, model",
                    )?;
                    let members: Vec<Value> = st
                        .query_map([lid], |r| {
                            Ok(json!({"file_id": r.get::<_, String>(0)?, "source": r.get::<_, String>(1)?,
                                      "model": r.get::<_, String>(2)?, "sign": r.get::<_, i64>(3)?,
                                      "confidence": r.get::<_, f64>(4)?}))
                        })?
                        .collect::<rusqlite::Result<_>>()?;
                    snap["members"] = Value::Array(members);
                }
                snapshots.push(snap);
                for fid in files {
                    evidence.push(self.file_evidence(fid, lid, &kind)?);
                }
            }
        }
        let kind = proposal_kind.map(Value::from).unwrap_or(Value::Null);
        let targets: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, item)| {
                item["files"] == json!(files)
                    && item["labels"] == json!(labels)
                    && item["kind"] == kind
            })
            .map(|(k, _)| k.clone())
            .collect();
        let answers: Vec<Value> = targets
            .iter()
            .filter_map(|k| self.pending.shift_remove(k))
            .collect();
        for key in &targets {
            self.con.execute(
                "UPDATE decision_proposals SET answered=1 WHERE session=? AND target=?",
                params![self.session, key],
            )?;
        }
        let action = if action == "set" && !answers.is_empty() {
            "confirm"
        } else {
            action
        };
        let mut confidence = answers
            .iter()
            .find_map(|a| a.get("confidence").and_then(Value::as_f64));
        if confidence.is_none() && evidence.len() == 1 {
            confidence = evidence[0]["confidence"].as_f64();
        }
        let uuids = skrynia_store::journal::resolve_legacy(
            self.con,
            &labels.iter().cloned().map(Value::from).collect::<Vec<_>>(),
        )?;
        let versions = self.versions()?;
        self.con.execute(
            "INSERT INTO decisions(at,user_id,action,files,labels,answered_proposal,confidence,evidence,
             versions,session,unanswered,details,label_uuids) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                skrynia_store::now(),
                1,
                action,
                skrynia_store::dumps(&json!(files)),
                skrynia_store::dumps(&json!(labels)),
                !answers.is_empty(),
                confidence,
                skrynia_store::dumps(&json!({"labels": snapshots, "files": evidence, "proposals": answers})),
                skrynia_store::dumps(&versions),
                self.session,
                skrynia_store::dumps(&Value::Array(self.pending.values().cloned().collect())),
                skrynia_store::dumps(&details),
                skrynia_store::dumps(&json!(uuids)),
            ],
        )?;
        Ok(action.to_owned())
    }
}
