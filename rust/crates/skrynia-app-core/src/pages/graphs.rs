//! «Статистика та імпорти» and «Голоси ознак»: what the archive holds, the last imports, and how the
//! fused graphs voted when the background grouping last built the events (the old app's `/archive`
//! and `/fusion`). Nothing here changes the archive; «Перерахувати» only asks the background grouping.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_graphs::facts::{self, Facts, LoadOptions};
use skrynia_graphs::fusion::{levels, Model};
use skrynia_graphs::graphs::event_graphs;
use skrynia_labels::{UNCERTAIN, UNPARSED};

use super::{hits, n};
use crate::{err, Core, Res};

fn count(con: &Connection, sql: &str, p: impl rusqlite::Params) -> Res<i64> {
    con.query_row(sql, p, |r| r.get(0)).map_err(err)
}

// ---------------------------------------------------------------- «Статистика та імпорти»

/// Room on disk in words: `2,4 ГБ`, `310 МБ`, `12 КБ`.
pub fn bytes_text(n: i64) -> String {
    for (unit, k) in [("ГБ", 1u64 << 30), ("МБ", 1 << 20), ("КБ", 1 << 10)] {
        if n as u64 >= k {
            let v = n as f64 / k as f64;
            let t = if v >= 10.0 {
                format!("{v:.0}")
            } else {
                format!("{v:.1}")
            };
            return format!("{} {unit}", t.replace('.', ","));
        }
    }
    format!("{} Б", n.max(0))
}

pub fn stats(core: &Core) -> Res<Value> {
    let con = core.reader()?;
    let service = "SELECT COUNT(DISTINCT file_id) FROM applied_statements fl JOIN label_details l
                   ON l.id=fl.label_id WHERE l.type='service' AND l.name=?";
    let size: i64 = count(&con, "SELECT COALESCE(SUM(size),0) FROM files", [])?;
    // the room the duplicates take, and how much of it the user keeps on purpose
    let d = super::records::dups(core)?;
    let dup_bytes = d["bytes"].as_i64().unwrap_or(0);
    let agreed = d["agreed_bytes"].as_i64().unwrap_or(0);
    let dups_name = if agreed > 0 {
        format!("Дублі займають, з них навмисних {}", bytes_text(agreed))
    } else {
        "Дублі займають".to_string()
    };
    let cards = json!([
        {"name": "Файлів", "value": count(&con, "SELECT COUNT(*) FROM files", [])?, "go": "search"},
        {"name": "Обсяг, ГБ", "value": format!("{:.2}", size as f64 / 1e9)},
        {"name": "Груп файлів", "value": count(&con, "SELECT COUNT(*) FROM label_details WHERE type='event'", [])?},
        {"name": UNCERTAIN, "value": count(&con, service, [UNCERTAIN])?, "go": "unsure"},
        {"name": UNPARSED, "value": count(&con, service, [UNPARSED])?, "go": "unread"},
        {"name": dups_name, "value": bytes_text(dup_bytes), "go": "dups"},
        {"name": "У черзі", "value": count(&con, "SELECT COUNT(*) FROM tasks WHERE state='queued'", [])?},
    ]);
    let mut kinds = Vec::new();
    {
        let mut st = con
            .prepare("SELECT kind, COUNT(*) FROM files GROUP BY kind ORDER BY 2 DESC")
            .map_err(err)?;
        let mut rows = st.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            let k: String = r.get(0).map_err(err)?;
            let c: i64 = r.get(1).map_err(err)?;
            kinds.push(json!({"kind": skrynia_parse::parse::kind_ua(&k), "count": c}));
        }
    }
    let mut batches = Vec::new();
    {
        let mut st = con
            .prepare("SELECT id, root, started_at, stats FROM batches ORDER BY id DESC LIMIT 10")
            .map_err(err)?;
        let mut rows = st.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            let stats: Option<String> = r.get(3).map_err(err)?;
            let s: Value = stats
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or(Value::Null);
            let summary = if s.as_object().is_none_or(|o| o.is_empty()) {
                "…".to_owned()
            } else {
                let g = |k: &str| s.get(k).and_then(Value::as_i64).unwrap_or(0);
                format!(
                    "нових {}, уже були {}, помилок {}",
                    g("new"),
                    g("copies"),
                    g("errors")
                )
            };
            batches.push(json!({
                "id": r.get::<_, i64>(0).map_err(err)?,
                "root": r.get::<_, Option<String>>(1).map_err(err)?,
                "started": r.get::<_, Option<String>>(2).map_err(err)?,
                "summary": summary,
            }));
        }
    }
    Ok(json!({"cards": cards, "kinds": kinds, "batches": batches}))
}

// ---------------------------------------------------------------- «Голоси ознак»

/// The events the background grouping built last, as it stored them.
fn stored(con: &Connection) -> Res<Option<Value>> {
    let raw: Option<String> = con
        .query_row(
            "SELECT value FROM meta WHERE key='fusion_events'",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(err)?;
    Ok(raw.and_then(|t| serde_json::from_str(&t).ok()))
}

fn ids_of(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_owned))
        .collect()
}

/// When each file not in the trash was taken.
fn taken(con: &Connection) -> Res<HashMap<String, String>> {
    let mut st = con
        .prepare("SELECT id, COALESCE(taken_at,'') FROM files WHERE trashed_at IS NULL")
        .map_err(err)?;
    let out = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(err)?
        .collect::<rusqlite::Result<HashMap<String, String>>>()
        .map_err(err)?;
    Ok(out)
}

fn span(when: &HashMap<String, String>, ids: &[String]) -> (String, String) {
    let mut d: Vec<&str> = ids
        .iter()
        .filter_map(|f| when.get(f).map(String::as_str))
        .filter(|t| !t.is_empty())
        .collect();
    d.sort_unstable();
    match (d.first(), d.last()) {
        (Some(a), Some(b)) => (a.to_string(), b.to_string()),
        _ => (String::new(), String::new()),
    }
}

fn span_text(a: &str, b: &str) -> String {
    let (a10, b10): (String, String) = (a.chars().take(10).collect(), b.chars().take(10).collect());
    if a10 == b10 {
        a10
    } else {
        format!("{a10} — {b10}")
    }
}

/// An even sample of `k` files, in time order.
fn sample(when: &HashMap<String, String>, ids: &[String], k: usize) -> Vec<String> {
    let mut ids: Vec<String> = ids
        .iter()
        .filter(|f| when.contains_key(*f))
        .cloned()
        .collect();
    ids.sort_by(|a, b| when[a].cmp(&when[b]));
    if ids.len() <= k {
        return ids;
    }
    (0..k).map(|j| ids[j * ids.len() / k].clone()).collect()
}

pub fn votes(core: &Core, args: &Value) -> Res<Value> {
    let con = core.reader()?;
    let asked = skrynia_review::background::wanted(&con);
    let Some(res) = stored(&con)? else {
        return Ok(json!({"empty": true, "asked": asked}));
    };
    let when = taken(&con)?;
    let groups: Vec<Vec<String>> = res["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ids_of)
        .collect();
    let trace: HashMap<String, Value> = res["trace"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| Some((t["step"].as_str()?.to_owned(), t.clone())))
        .collect();
    let mut sessions: Vec<(String, String, Vec<usize>)> = res["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|ps| {
            let ps: Vec<usize> = ps
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_u64().map(|p| p as usize))
                .filter(|p| *p < groups.len())
                .collect();
            let files: Vec<String> = ps.iter().flat_map(|p| groups[*p].clone()).collect();
            let (a, b) = span(&when, &files);
            (b, a, ps)
        })
        .collect();
    sessions.sort_by(|x, y| (&y.0, &y.1).cmp(&(&x.0, &x.1)));
    let total = sessions.len();
    let limit = if args.get("all").and_then(Value::as_bool) == Some(true) {
        total
    } else {
        n(args, "limit", 60)
    };
    let mut shown = Vec::new();
    for (last, first, ps) in sessions.into_iter().take(limit) {
        let mut parts = Vec::new();
        for p in ps {
            let g: Vec<String> = groups[p]
                .iter()
                .filter(|f| when.contains_key(*f))
                .cloned()
                .collect();
            if g.is_empty() {
                continue; // in the bin now
            }
            let (a, b) = span(&when, &g);
            parts.push(
                json!({"index": p, "count": g.len(), "span": span_text(&a, &b),
                              "sample": hits(&con, &sample(&when, &g, 10))?}),
            );
        }
        if parts.is_empty() {
            continue;
        }
        let files: i64 = parts.iter().map(|p| p["count"].as_i64().unwrap_or(0)).sum();
        shown.push(json!({"span": span_text(&first, &last), "count": files, "parts": parts}));
    }
    let weights: Vec<Value> = res["weights"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|w| json!({"graph": w["graph"], "level": w["level"], "vote": w["vote"]}))
        .collect();
    Ok(json!({
        "computed": res["computed"],
        "pause": res["pause"],
        "files": trace.get("факти").map_or(Value::Null, |t| t["files"].clone()),
        "pairs": trace.get("пари-кандидати").map_or(Value::Null, |t| t["pairs"].clone()),
        "parts": groups.len(),
        "sessions": shown,
        "total": total,
        "compare": res["compare"],
        "weights": weights,
        "asked": asked,
    }))
}

/// Why pieces of files hold together (`b` = None) or are apart: for the pairs between them, the
/// average P(together) and each graph's average vote and the level it sees most (Python
/// `fusion.explain`; above `max_pairs` an even spread of the pairs is taken).
fn explain(
    f: &[Facts],
    a: &[usize],
    b: Option<&[usize]>,
    model: &Model,
    max_pairs: usize,
) -> Value {
    let count = match b {
        None => a.len() * a.len().saturating_sub(1) / 2,
        Some(b) => a.len() * b.len(),
    };
    let ranks: Vec<usize> = if count > max_pairs {
        (0..max_pairs).map(|j| j * count / max_pairs).collect()
    } else {
        (0..count).collect()
    };
    let pairs: Vec<(usize, usize)> = match b {
        None => {
            let offsets: Vec<usize> = (0..a.len())
                .map(|i| i * (2 * a.len() - i - 1) / 2)
                .collect();
            ranks
                .iter()
                .map(|&k| {
                    let i = offsets.partition_point(|&o| o <= k) - 1;
                    (a[i], a[i + 1 + k - offsets[i]])
                })
                .collect()
        }
        Some(b) => ranks
            .iter()
            .map(|&k| (a[k / b.len()], b[k % b.len()]))
            .collect(),
    };
    if pairs.is_empty() {
        return json!({"pairs": 0});
    }
    let l = levels(f, &pairs, &model.graphs);
    let p = model.score(&l);
    let w = model.weights();
    let mut rows = Vec::new();
    for (c, g) in model.graphs.iter().enumerate() {
        let names = g.levels();
        let mut seen = vec![0usize; names.len()];
        let mut vote = 0.0;
        for r in 0..l.rows() {
            let lv = l.get(r, c);
            if lv >= 0 {
                seen[lv as usize] += 1;
                vote += w[c][lv as usize];
            }
        }
        let known: usize = seen.iter().sum();
        if known == 0 {
            rows.push(json!({"graph": g.name(), "known": 0.0, "vote": 0.0, "level": "не знає", "share": 1.0}));
            continue;
        }
        let top = (0..seen.len())
            .max_by_key(|&k| (seen[k], std::cmp::Reverse(k)))
            .unwrap_or(0);
        let r3 = |x: f64, d: i32| (x * 10f64.powi(d)).round() / 10f64.powi(d);
        rows.push(json!({
            "graph": g.name(),
            "known": r3(known as f64 / l.rows() as f64, 3),
            "vote": r3(vote / l.rows() as f64, 2), // unknown counts as 0
            "level": names[top],
            "share": r3(seen[top] as f64 / known as f64, 3),
        }));
    }
    let kinds = |ix: &[usize]| {
        let mut out: Vec<(String, usize)> = Vec::new();
        for &i in ix {
            let k = f[i].kind_pic.clone().unwrap_or_else(|| "не знає".into());
            match out.iter_mut().find(|(n, _)| *n == k) {
                Some(e) => e.1 += 1,
                None => out.push((k, 1)),
            }
        }
        out.sort_by(|x, y| y.1.cmp(&x.1));
        Value::Array(out.into_iter().map(|(k, n)| json!([k, n])).collect())
    };
    let avg = p.iter().sum::<f64>() / p.len() as f64;
    let max = p.iter().cloned().fold(f64::MIN, f64::max);
    json!({
        "pairs": pairs.len(),
        "p_avg": (avg * 1000.0).round() / 1000.0,
        "p_max": (max * 1000.0).round() / 1000.0,
        "start": ((model.prior / (1.0 - model.prior)).ln() * 100.0).round() / 100.0,
        "graphs": rows,
        "kinds_a": kinds(a),
        "kinds_b": b.map(kinds),
    })
}

fn day(s: &str) -> Option<NaiveDateTime> {
    let s: String = s.chars().take(19).collect();
    NaiveDateTime::parse_from_str(&s, "%Y-%m-%dT%H:%M:%S").ok()
}

/// One part of the events: its files, why they hold together, and why the parts near it in time (up to
/// a day) are apart.
pub fn votes_part(core: &Core, args: &Value) -> Res<Value> {
    let con = core.reader()?;
    let res = stored(&con)?
        .ok_or("Групи файлів ще не рахувались: зачекай, поки Скриня дійде до них у фоні.")?;
    let k = args
        .get("index")
        .and_then(Value::as_u64)
        .map(|k| k as usize)
        .ok_or("немає такої частини")?;
    let groups: Vec<Vec<String>> = res["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .map(ids_of)
        .collect();
    if k >= groups.len() {
        return Err("Групи файлів уже перераховані: відкрий «Голоси ознак» знову.".into());
    }
    let when = taken(&con)?;
    let all = facts::load(&con, &LoadOptions::default()).map_err(err)?;
    let idx: HashMap<&str, usize> = all
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id.as_str(), i))
        .collect();
    let outing = res["outing"].as_bool().unwrap_or(false);
    let model = Model::from_table(
        res["weights"].as_array().map_or(&[][..], Vec::as_slice),
        res["prior"].as_f64().unwrap_or(0.5),
        event_graphs(outing),
        &res["params"],
    )
    .ok_or("Ці групи рахувала інша версія Скрині: натисни «Перерахувати».")?;
    let me: Vec<String> = groups[k]
        .iter()
        .filter(|f| idx.contains_key(f.as_str()))
        .cloned()
        .collect();
    let me_ix: Vec<usize> = me.iter().map(|f| idx[f.as_str()]).collect();
    let (a0, a1) = span(&when, &me);
    let mut files = me.clone();
    files.sort_by(|a, b| when.get(a).cmp(&when.get(b)));
    let siblings = res["sessions"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|ps| {
            ps.as_array()
                .is_some_and(|v| v.iter().any(|p| p.as_u64() == Some(k as u64)))
        })
        .and_then(Value::as_array)
        .map_or(1, Vec::len);
    let mut near = Vec::new();
    if let (Some(lo), Some(hi)) = (day(&a0), day(&a1)) {
        for (j, g) in groups.iter().enumerate() {
            if j == k {
                continue;
            }
            let (b0, b1) = span(&when, g);
            let (Some(blo), Some(bhi)) = (day(&b0), day(&b1)) else {
                continue;
            };
            let gap = (blo - hi).max(lo - bhi).max(chrono::Duration::zero());
            if gap <= chrono::Duration::days(1) {
                near.push((gap, std::cmp::Reverse(g.len()), j));
            }
        }
    }
    near.sort();
    let mut apart = Vec::new();
    for (_, _, j) in near.into_iter().take(8) {
        let g: Vec<String> = groups[j]
            .iter()
            .filter(|f| idx.contains_key(f.as_str()))
            .cloned()
            .collect();
        let g_ix: Vec<usize> = g.iter().map(|f| idx[f.as_str()]).collect();
        let (b0, b1) = span(&when, &g);
        apart.push(json!({
            "index": j, "count": g.len(), "span": span_text(&b0, &b1),
            "sample": hits(&con, &sample(&when, &g, 12))?,
            "why": explain(&all, &me_ix, Some(&g_ix), &model, 20_000),
        }));
    }
    Ok(json!({
        "span": span_text(&a0, &a1),
        "count": me.len(),
        "files": hits(&con, &files)?,
        "siblings": siblings,
        "why": explain(&all, &me_ix, None, &model, 20_000),
        "near": apart,
    }))
}
