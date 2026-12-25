//! Labels and their memberships (Python: `db.label_id`, `db.assign`, `label_schema.search` …).
//!
//! Every function here that writes must run inside [`crate::Archive::write`] or a writer job.

use std::collections::HashMap;

use rusqlite::types::Value as SqlValue;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_labels::{is_service_role, membership_source, name_key, tree, SENSITIVE, UNCERTAIN};

use crate::{dumps, now, require_write, Error, Result};

/// Who sees a label that is not a service label: only its author, or everyone in the shared space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Own,
    Shared,
}

impl Scope {
    fn as_str(self) -> &'static str {
        match self {
            Scope::Own => "own",
            Scope::Shared => "shared",
        }
    }
}

/// A label id or the root (stored as the integer 0, as the Python code does).
pub(crate) fn id_or_zero(id: Option<&str>) -> SqlValue {
    match id {
        Some(id) => SqlValue::Text(id.to_owned()),
        None => SqlValue::Integer(0),
    }
}

/// Python truthiness of a JSON value.
pub(crate) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

fn json_to_sql(value: &Value) -> SqlValue {
    match value {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(*b as i64),
        Value::Number(n) => n
            .as_i64()
            .map(SqlValue::Integer)
            .unwrap_or_else(|| SqlValue::Real(n.as_f64().unwrap_or(0.0))),
        Value::String(s) => SqlValue::Text(s.clone()),
        other => SqlValue::Text(dumps(other)),
    }
}

/// Python's `name.strip()[:200] or "?"`.
fn clean_name(name: &str) -> String {
    let cut: String = tree::python_strip(name).chars().take(200).collect();
    if cut.is_empty() {
        "?".into()
    } else {
        cut
    }
}

/// The id of a label, created if it does not exist yet (`db.label_id`).
///
/// A label is found by its role, its context parent, its name and its scope; an own label also by its
/// author. Service roles are always shared. `extra` holds the label's properties; `part_of` in it becomes
/// a "part of" link to that label.
pub fn label_id(
    con: &Connection,
    role: &str,
    name: &str,
    parent: Option<&str>,
    extra: Option<&Map<String, Value>>,
    author: Option<i64>,
    scope: Scope,
) -> Result<String> {
    require_write(con)?;
    let name = clean_name(name);
    let service = is_service_role(role);
    let level = if service { Scope::Shared } else { scope }.as_str();
    let found: Option<String> = con
        .query_row(
            "SELECT id FROM labels WHERE role=? AND context_parent=? AND name=? AND level=?
             AND (level='shared' OR author IS ?)",
            params![role, id_or_zero(parent), name, level, author],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = found {
        return Ok(id);
    }
    let empty = Map::new();
    let props = extra.unwrap_or(&empty);
    let kept: Map<String, Value> = props
        .iter()
        .filter(|(k, _)| *k != "part_of")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let sensitive = truthy(props.get("sensitive")) || (role == "service" && name == SENSITIVE);
    let id = uuid::Uuid::new_v4().to_string();
    let t = now();
    con.execute(
        "INSERT INTO labels(id,name,name_key,author,level,service,sensitive,nsfw,properties,
         created_at,updated_at,role,context_parent) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            id,
            name,
            name_key(&name),
            author,
            level,
            service,
            sensitive,
            truthy(props.get("nsfw")),
            dumps(&Value::Object(kept)),
            t,
            t,
            role,
            id_or_zero(parent)
        ],
    )?;
    if let Some(part_of) = props.get("part_of").filter(|v| truthy(Some(v))) {
        con.execute(
            "UPDATE label_details SET extra=json_set(extra,'$.part_of',?) WHERE id=?",
            params![json_to_sql(part_of), id],
        )?;
    }
    Ok(id)
}

/// A value of a facet: `facet(con, "Рік", "2024")` is «Рік › 2024».
pub fn facet(con: &Connection, facet_name: &str, value: &str) -> Result<String> {
    let parent = label_id(con, "facet", facet_name, None, None, None, Scope::Own)?;
    label_id(con, "facet", value, Some(&parent), None, None, Scope::Own)
}

/// The personal space label of a user.
pub fn personal_space(con: &Connection, user_id: i64) -> Result<String> {
    label_id(
        con,
        "space",
        &format!("особисте:{user_id}"),
        None,
        None,
        None,
        Scope::Own,
    )
}

/// Options of [`assign`]; the defaults are those of the Python function.
#[derive(Debug, Clone)]
pub struct Assign<'a> {
    /// Who exactly set it: a reader, a model, a rule.
    pub model: &'a str,
    /// 1 = yes, -1 = surely not.
    pub sign: i32,
    pub confidence: f64,
    /// JSON stored with the membership (number in a series, reason for doubt …).
    pub value: Option<Value>,
    /// Count this assignment as an independent confirmation.
    pub confirm: bool,
    /// What the user did: `set` or `confirmed`.
    pub statement_source: Option<&'a str>,
    /// `archive`, `historical` or `user`.
    pub attribution: Option<&'a str>,
    pub user_id: i64,
}

impl Default for Assign<'_> {
    fn default() -> Self {
        Self {
            model: "",
            sign: 1,
            confidence: 1.0,
            value: None,
            confirm: false,
            statement_source: None,
            attribution: None,
            user_id: 1,
        }
    }
}

/// The vote stored for a membership: the sign times the confidence, kept strictly inside (-1, 1).
#[allow(clippy::manual_clamp)] // like Python's min/max, a NaN confidence gives the smallest vote, not NaN
pub fn vote(sign: i32, confidence: f64) -> f64 {
    f64::from(sign) * confidence.max(f64::MIN_POSITIVE).min(0.99)
}

/// Put a label on a file (`db.assign`). Assigning again from the same source updates the confidence;
/// `confirm` also counts it as an independent confirmation. The archive never overwrites a statement
/// the user made himself.
pub fn assign(
    con: &Connection,
    file_id: &str,
    label: &str,
    source: &str,
    opt: &Assign,
) -> Result<()> {
    require_write(con)?;
    let t = now();
    let user = (source == "user").then_some(opt.user_id);
    let find = || -> rusqlite::Result<Option<(i64, bool, String, String)>> {
        con.query_row(
            "SELECT rowid,solid,source,attribution FROM file_labels WHERE file_id=? AND label_id=?
             AND provenance=? AND model=? AND user_id IS ?",
            params![file_id, label, source, opt.model, user],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
    };
    let mut row = find()?;
    // the user's own statement lives in user_labels (schema 10); the row here is its copy
    if source == "user" && opt.model.is_empty() {
        let was_his = row.as_ref().is_some_and(|r| r.3 == "user");
        let his = match opt.attribution {
            Some(a) => a == "user",
            None => was_his,
        };
        if his {
            let how = match opt.statement_source.filter(|s| !s.is_empty()) {
                Some("confirmed") => "confirmed",
                Some(_) => "set",
                None => match row.as_ref().map(|r| r.2.as_str()) {
                    Some("confirmed") => "confirmed",
                    _ => "set",
                },
            };
            con.execute(
                "INSERT INTO user_labels(file_id,label_id,user_id,yes,how,at) VALUES(?,?,?,?,?,?)
                 ON CONFLICT(file_id,label_id,user_id) DO UPDATE SET yes=excluded.yes,how=excluded.how,at=excluded.at",
                params![file_id, label, opt.user_id, opt.sign > 0, how, t],
            )?;
            row = find()?;
        } else if was_his {
            // he takes his word back (an undo to what was before it): it leaves his store
            con.execute(
                "DELETE FROM user_labels WHERE file_id=? AND label_id=? AND user_id=?",
                params![file_id, label, opt.user_id],
            )?;
            row = find()?;
        }
    }
    let row = row.map(|(id, solid, src, _)| (id, solid, src));
    if let Some((_, true, _)) = row {
        if source != "user" {
            return Ok(());
        }
    }
    let role: Option<String> = con
        .query_row("SELECT role FROM labels WHERE id=?", [label], |r| r.get(0))
        .optional()?
        .ok_or_else(|| Error::MissingLabel(label.to_owned()))?;
    let statement = opt
        .statement_source
        .filter(|s| !s.is_empty())
        .or(row.as_ref().map(|(_, _, s)| s.as_str()));
    let kind = membership_source(
        role.as_deref(),
        Some(source),
        Some(opt.model),
        statement,
        Some(opt.confidence),
    )
    .map_err(|e| rusqlite::Error::UserFunctionError(Box::new(e)))?;
    let value = vote(opt.sign, opt.confidence);
    let properties = match row {
        // what he said with the label before (the faces it is about, the story) stays with it: putting the
        // label on again, or taking it off, says nothing about that
        Some((rowid, _, _)) if source == "user" && opt.model.is_empty() => {
            let old: Option<String> =
                con.query_row("SELECT properties FROM file_labels WHERE rowid=?", [rowid], |r| r.get(0))?;
            with_said(old, opt.value.as_ref())
        }
        _ => opt.value.as_ref().map(dumps),
    };
    match row {
        Some((rowid, _, _)) => {
            con.execute(
                "UPDATE file_labels SET source=?,value=?,confidence=?,properties=?,updated_at=?,
                 confirmations=confirmations+?,attribution=coalesce(?,attribution) WHERE rowid=?",
                params![
                    kind,
                    value,
                    opt.confidence,
                    properties,
                    t,
                    opt.confirm as i64,
                    opt.attribution,
                    rowid
                ],
            )?;
        }
        None => {
            con.execute(
                "INSERT INTO file_labels(file_id,label_id,user_id,source,model,provenance,value,
                 confidence,properties,confirmations,created_at,updated_at,attribution,solid)
                 VALUES(?,?,?,?,?,?,?,?,?,1,?,?,?,?)",
                params![
                    file_id,
                    label,
                    user,
                    kind,
                    opt.model,
                    source,
                    value,
                    opt.confidence,
                    properties,
                    t,
                    t,
                    opt.attribution.unwrap_or("archive"),
                    source == "user"
                ],
            )?;
        }
    }
    Ok(())
}

fn object(text: Option<&str>) -> Option<Map<String, Value>> {
    match serde_json::from_str(text?) {
        Ok(Value::Object(m)) => Some(m),
        _ => None,
    }
}

/// The properties of his statement with the new ones over them.
fn with_said(old: Option<String>, new: Option<&Value>) -> Option<String> {
    match (object(old.as_deref()), new) {
        (_, None) => old,
        (Some(mut m), Some(Value::Object(new))) => {
            m.extend(new.clone());
            Some(dumps(&Value::Object(m)))
        }
        (_, Some(new)) => Some(dumps(new)),
    }
}

/// The part of a merge of two labels that [`assign`] does not see: the faces he named with the label that
/// goes (`from`) are named with the one that stays (`to`). Call it when the memberships have moved.
pub fn carry_faces(con: &Connection, from: &str, to: &str) -> Result<()> {
    require_write(con)?;
    let rows: Vec<(i64, Option<String>, String)> = con
        .prepare(
            "SELECT t.rowid,t.properties,f.properties FROM file_labels f JOIN file_labels t
             ON t.file_id=f.file_id AND t.label_id=?2 AND coalesce(t.user_id,1)=coalesce(f.user_id,1)
             AND t.provenance='user' AND t.model='' AND t.value>0
             WHERE f.label_id=?1 AND f.provenance='user' AND f.model='' AND f.value>0
             AND json_type(f.properties,'$.faces')='array'",
        )?
        .query_map([from, to], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (rowid, kept, gone) in rows {
        let mut said = object(kept.as_deref()).unwrap_or_default();
        let list = |m: &Map<String, Value>| m.get("faces").and_then(Value::as_array).cloned().unwrap_or_default();
        let mut faces = list(&said);
        for f in list(&object(Some(&gone)).unwrap_or_default()) {
            if !faces.contains(&f) {
                faces.push(f);
            }
        }
        said.insert("faces".into(), Value::Array(faces));
        con.execute(
            "UPDATE file_labels SET properties=? WHERE rowid=?",
            params![dumps(&Value::Object(said)), rowid],
        )?;
    }
    Ok(())
}

/// Take a label off a file, unless the user's statement holds it (`db.unassign`).
pub fn unassign(
    con: &Connection,
    file_id: &str,
    label: &str,
    source: &str,
    model: &str,
) -> Result<()> {
    require_write(con)?;
    con.execute(
        "DELETE FROM label_statements WHERE file_id=? AND label_id=? AND source=? AND model=? AND solid=0",
        params![file_id, label, source, model],
    )?;
    Ok(())
}

/// The service label «Невпевнено»: `reason_key` names who doubts (events, dates …) so that exactly that
/// doubt can be cleared later; `about` is the label the doubt is about.
pub fn mark_uncertain(
    con: &Connection,
    file_id: &str,
    reason_key: &str,
    reason: &str,
    confidence: f64,
    about: Option<&str>,
) -> Result<()> {
    let mut value = json!({ "чому": reason });
    if let Some(about) = about {
        value["мітка"] = Value::String(about.to_owned());
    }
    let label = label_id(con, "service", UNCERTAIN, None, None, None, Scope::Own)?;
    assign(
        con,
        file_id,
        &label,
        "model",
        &Assign {
            model: reason_key,
            confidence,
            value: Some(value),
            ..Default::default()
        },
    )
}

pub fn clear_uncertain(con: &Connection, file_id: &str, reason_key: &str) -> Result<()> {
    let label = label_id(con, "service", UNCERTAIN, None, None, None, Scope::Own)?;
    unassign(con, file_id, &label, "model", reason_key)
}

/// The viewer's own name for a shared label, under its stable id (`label_schema.set_personal_name`).
pub fn set_personal_name(con: &Connection, label: &str, user: i64, name: &str) -> Result<()> {
    require_write(con)?;
    con.execute(
        "INSERT INTO personal_label_names(label_id,user_id,name,name_key)
         SELECT id,?,?,? FROM labels WHERE id=? AND level='shared'
         ON CONFLICT(user_id,label_id) DO UPDATE SET name=excluded.name,name_key=excluded.name_key",
        params![user, name, name_key(name), label],
    )?;
    Ok(())
}

/// One label found by [`search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelHit {
    pub id: String,
    pub name: String,
    pub name_key: String,
}

/// Edit distance with an adjacent transposition counted as one mistyped pair.
pub fn distance(left: &str, right: &str) -> usize {
    let a: Vec<char> = left.chars().collect();
    let b: Vec<char> = right.chars().collect();
    let mut before_previous: Vec<usize> = (0..=b.len()).collect();
    let mut previous = before_previous.clone();
    for i in 1..=a.len() {
        let mut current = vec![i];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let best = (current[j - 1] + 1)
                .min(previous[j] + 1)
                .min(previous[j - 1] + cost);
            current.push(best);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                current[j] = current[j].min(before_previous[j - 2] + 1);
            }
        }
        before_previous = std::mem::replace(&mut previous, current);
    }
    previous[b.len()]
}

/// Labels visible to `user_id` whose name matches, from prefix and trigram candidates
/// (`label_schema.search`). The viewer's own names for shared labels are searched too.
pub fn search(con: &Connection, name: &str, user_id: i64, limit: usize) -> Result<Vec<LabelHit>> {
    let key = name_key(&name.chars().take(200).collect::<String>());
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let mut found: Vec<LabelHit> = Vec::new();
    found.extend(matches(con, &key, user_id, limit, false)?);
    found.extend(matches(con, &key, user_id, limit, true)?);
    // A later match of the same label replaces the earlier one, as in a Python dict.
    let mut by_id: HashMap<String, LabelHit> = HashMap::new();
    for hit in found {
        by_id.insert(hit.id.clone(), hit);
    }
    let mut hits: Vec<LabelHit> = by_id.into_values().collect();
    hits.sort_by(|x, y| {
        let rank = |h: &LabelHit| (h.name_key != key, !h.name_key.starts_with(&key));
        rank(x)
            .cmp(&rank(y))
            .then_with(|| x.name_key.cmp(&y.name_key))
            .then_with(|| x.id.cmp(&y.id))
    });
    hits.truncate(limit);
    Ok(hits)
}

fn matches(
    con: &Connection,
    key: &str,
    viewer: i64,
    limit: usize,
    personal: bool,
) -> Result<Vec<LabelHit>> {
    let (table, index, fields) = if personal {
        (
            "n",
            "personal_names_fts",
            "SELECT l.id,n.name,n.name_key FROM personal_label_names n JOIN labels l ON l.id=n.label_id
             WHERE n.user_id=:viewer AND (l.level='shared' OR l.author IS NULL OR l.author=:viewer)",
        )
    } else {
        (
            "l",
            "label_names",
            "SELECT l.id,l.name,l.name_key FROM labels l
             WHERE (l.level='shared' OR l.author IS NULL OR l.author=:viewer)
             AND NOT EXISTS (SELECT 1 FROM personal_label_names n
                             WHERE n.user_id=:viewer AND n.label_id=l.id)",
        )
    };
    let fields = format!("{fields} AND l.service=0");
    let hit = |r: &rusqlite::Row| {
        Ok(LabelHit {
            id: r.get(0)?,
            name: r.get(1)?,
            name_key: r.get(2)?,
        })
    };
    let direct_sql = format!(
        "{fields} AND {table}.name_key LIKE :prefix ORDER BY {table}.name_key<>:key, \
         {table}.name_key COLLATE NOCASE,l.id LIMIT :cap"
    );
    let prefix = format!("{key}%");
    let mut direct: Vec<LabelHit> = con
        .prepare(&direct_sql)?
        .query_map(
            rusqlite::named_params! {":viewer": viewer, ":key": key, ":prefix": prefix, ":cap": limit as i64},
            hit,
        )?
        .collect::<rusqlite::Result<_>>()?;
    let chars: Vec<char> = key.chars().collect();
    if chars.len() < 3 || direct.len() >= limit {
        return Ok(direct);
    }
    let mut grams: Vec<String> = chars.windows(3).map(|w| w.iter().collect()).collect();
    grams.sort();
    grams.dedup();
    let query = grams
        .iter()
        .map(|g| format!("\"{g}\""))
        .collect::<Vec<_>>()
        .join(" OR ");
    let fuzzy_sql = format!(
        "{fields} AND {table}.rowid IN (SELECT rowid FROM {index} WHERE {index} MATCH :search \
         ORDER BY rank LIMIT :cap)"
    );
    let fuzzy: Vec<LabelHit> = con
        .prepare(&fuzzy_sql)?
        .query_map(
            rusqlite::named_params! {":viewer": viewer, ":search": query, ":cap": limit.max(100) as i64},
            hit,
        )?
        .collect::<rusqlite::Result<_>>()?;
    direct.extend(
        fuzzy
            .into_iter()
            .filter(|h| distance(key, &h.name_key) <= 1),
    );
    Ok(direct)
}
