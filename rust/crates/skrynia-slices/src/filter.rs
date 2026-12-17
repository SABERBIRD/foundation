//! The label filter: labels with «і» (all), «або» (any) and «без» (not), nested as deep as needed, and the
//! file's kind, date, people, places and distance from a point.
//!
//! The same structure is the window's JSON and a slice file's YAML:
//!
//! ```yaml
//! all:
//!   - label: "[[Шрайк]]"         # the user typed «Шрайк» or «Shrike»; the id is filled in
//!     id: 5b0e…
//!   - not:
//!       any:
//!         - label: "[[Шрайк червоний]]"
//!   - person: "[[Оля]]"          # a label in «Люди»
//!   - place: "[[Карпати]]"       # a label in «Місця»
//!   - kind: [image, video]
//!   - date: {from: "2024-05", to: "2024"}
//!   - near: {lat: 48.15, lon: 24.5, km: 30}
//! ```
//!
//! A map with several conditions means all of them. A condition this version does not know is refused,
//! never skipped, since skipping a «без» would show files the user excluded.
//!
//! **Which files have a label** (the same rule as the Python code's schema 9 `applied_statements`): a
//! positive statement that is not an open proposal of the archive (a proposed event, a spread label),
//! and no «not this» from the user. Proposals count only when the filter asks for them.

use rusqlite::functions::FunctionFlags;
use rusqlite::types::Value as Sql;
use rusqlite::Connection;
use serde_json::{json, Map, Value};

use crate::labels::{Index, Resolved, USER};
use crate::{err, link, unlink, Res};

/// How a label condition is named in a file, and which branch it looks in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    Label,
    /// A label in «Люди» (named faces among them).
    Person,
    /// A label in «Місця».
    Place,
}

impl Named {
    fn key(self) -> &'static str {
        match self {
            Named::Label => "label",
            Named::Person => "person",
            Named::Place => "place",
        }
    }

    /// The branch of the label tree it looks in.
    pub fn branch(self) -> Option<&'static str> {
        match self {
            Named::Label => None,
            Named::Person => Some("Люди"),
            Named::Place => Some("Місця"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cond {
    /// «і»: every one (none at all: every file).
    All(Vec<Cond>),
    /// «або»: at least one (none at all: no file).
    Any(Vec<Cond>),
    /// «без».
    Not(Box<Cond>),
    Label {
        named: Named,
        /// What the user typed or the file says, without brackets.
        text: String,
        /// The label, once known.
        id: Option<String>,
    },
    /// The file's kind: image, video, audio, document, archive, other.
    Kind(Vec<String>),
    /// The file's date between two days (each `YYYY`, `YYYY-MM` or `YYYY-MM-DD`, both ends included).
    Date {
        from: Option<String>,
        to: Option<String>,
    },
    /// Taken within `km` of a point (the photo's GPS).
    Near { lat: f64, lon: f64, km: f64 },
    /// Words inside the file (its text, name, folder or labels), as the text index has them.
    Text(String),
    /// Words the user kept in the formula though no label has that name: kept as typed, matches no file.
    Unknown(String),
}

const LOGIC: [&str; 3] = ["all", "any", "not"];
const LEAVES: [&str; 8] = [
    "label", "person", "place", "kind", "date", "near", "text", "unknown",
];

fn date_ok(d: &str) -> bool {
    let b = d.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    match b.len() {
        4 => digits(0..4),
        7 => digits(0..4) && b[4] == b'-' && digits(5..7),
        10 => digits(0..4) && b[4] == b'-' && digits(5..7) && b[7] == b'-' && digits(8..10),
        _ => false,
    }
}

fn number(v: &Value, what: &str) -> Res<f64> {
    v.as_f64()
        .or_else(|| {
            v.as_str()
                .and_then(|s| s.trim().replace(',', ".").parse().ok())
        })
        .ok_or_else(|| format!("«{what}» має бути числом"))
}

impl Cond {
    /// Read a condition from the window's JSON or a slice file.
    pub fn from_json(v: &Value) -> Res<Cond> {
        let m = v
            .as_object()
            .ok_or("умова фільтра має бути набором полів")?;
        if let Some(bad) = m
            .keys()
            .find(|k| !LOGIC.contains(&k.as_str()) && !LEAVES.contains(&k.as_str()) && *k != "id")
        {
            return Err(format!(
                "у фільтрі є умова «{bad}», якої ця версія Скрині не знає; онови програму"
            ));
        }
        let named: Vec<&str> = ["label", "person", "place"]
            .into_iter()
            .filter(|k| m.contains_key(*k))
            .collect();
        if m.contains_key("id") && named.len() != 1 {
            return Err("«id» у фільтрі стоїть не біля мітки".into());
        }
        let mut parts = Vec::new();
        for (k, v) in m {
            let c = match k.as_str() {
                "id" => continue,
                "all" | "any" => {
                    let list = match v {
                        Value::Array(a) => {
                            a.iter().map(Cond::from_json).collect::<Res<Vec<_>>>()?
                        }
                        Value::Object(_) => vec![Cond::from_json(v)?],
                        Value::Null => vec![],
                        _ => return Err(format!("«{k}» має бути списком умов")),
                    };
                    if k == "all" {
                        Cond::All(list)
                    } else {
                        Cond::Any(list)
                    }
                }
                "not" => match v {
                    // «without these»: a list under not means none of them
                    Value::Array(a) => Cond::Not(Box::new(Cond::Any(
                        a.iter().map(Cond::from_json).collect::<Res<Vec<_>>>()?,
                    ))),
                    _ => Cond::Not(Box::new(Cond::from_json(v)?)),
                },
                "label" | "person" | "place" => {
                    let named = match k.as_str() {
                        "person" => Named::Person,
                        "place" => Named::Place,
                        _ => Named::Label,
                    };
                    let text = v.as_str().map(unlink).unwrap_or_default();
                    let id = m
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .filter(|s| !s.is_empty());
                    if text.is_empty() && id.is_none() {
                        return Err("у фільтрі є порожня мітка".into());
                    }
                    Cond::Label { named, text, id }
                }
                "text" | "unknown" => {
                    let t = v.as_str().map(str::trim).unwrap_or_default().to_string();
                    if t.is_empty() {
                        return Err("у фільтрі є порожнє слово".into());
                    }
                    if k == "text" {
                        Cond::Text(t)
                    } else {
                        Cond::Unknown(t)
                    }
                }
                "kind" => {
                    let kinds: Vec<String> = match v {
                        Value::Array(a) => a
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect(),
                        Value::String(s) => vec![s.clone()],
                        _ => vec![],
                    };
                    if kinds.is_empty() {
                        return Err("вибери хоч один тип файлів".into());
                    }
                    Cond::Kind(kinds)
                }
                "date" => {
                    let get = |key: &str| -> Res<Option<String>> {
                        match v.get(key) {
                            None | Some(Value::Null) => Ok(None),
                            Some(x) => {
                                let s = match x {
                                    Value::Number(n) => n.to_string(),
                                    _ => x.as_str().unwrap_or("").trim().to_string(),
                                };
                                if s.is_empty() {
                                    Ok(None)
                                } else if date_ok(&s) {
                                    Ok(Some(s))
                                } else {
                                    Err(format!("дату «{s}» пиши як 2024, 2024-05 чи 2024-05-17"))
                                }
                            }
                        }
                    };
                    let (from, to) = (get("from")?, get("to")?);
                    if from.is_none() && to.is_none() {
                        return Err("у даті немає ні початку, ні кінця".into());
                    }
                    Cond::Date { from, to }
                }
                "near" => {
                    let lat = number(&v["lat"], "широта")?;
                    let lon = number(&v["lon"], "довгота")?;
                    let km = number(&v["km"], "км")?;
                    if !(-90.0..=90.0).contains(&lat)
                        || !(-180.0..=180.0).contains(&lon)
                        || km <= 0.0
                    {
                        return Err("місце: широта від −90 до 90, довгота від −180 до 180, відстань більша за 0".into());
                    }
                    Cond::Near { lat, lon, km }
                }
                _ => unreachable!("keys are checked above"),
            };
            parts.push(c);
        }
        match parts.len() {
            0 => Err("порожня умова фільтра".into()),
            1 => Ok(parts.pop().unwrap()),
            _ => Ok(Cond::All(parts)),
        }
    }

    /// The condition as JSON. `links`: labels as `[[name]]` (for a file) or plain words (for the window).
    pub fn to_json(&self, links: bool) -> Value {
        match self {
            Cond::All(c) => json!({"all": c.iter().map(|c| c.to_json(links)).collect::<Vec<_>>()}),
            Cond::Any(c) => json!({"any": c.iter().map(|c| c.to_json(links)).collect::<Vec<_>>()}),
            Cond::Not(c) => json!({"not": c.to_json(links)}),
            Cond::Label { named, text, id } => {
                let mut m = Map::new();
                m.insert(
                    named.key().into(),
                    json!(if links { link(text) } else { text.clone() }),
                );
                if let Some(id) = id {
                    m.insert("id".into(), json!(id));
                }
                Value::Object(m)
            }
            Cond::Kind(k) => json!({"kind": k}),
            Cond::Date { from, to } => {
                let mut m = Map::new();
                if let Some(f) = from {
                    m.insert("from".into(), json!(f));
                }
                if let Some(t) = to {
                    m.insert("to".into(), json!(t));
                }
                json!({"date": m})
            }
            Cond::Near { lat, lon, km } => json!({"near": {"lat": lat, "lon": lon, "km": km}}),
            Cond::Text(t) => json!({"text": t}),
            Cond::Unknown(t) => json!({"unknown": t}),
        }
    }

    /// Find the label of every label condition: by its id while the label exists (its current name is
    /// then written back, so a renamed label still reads right), otherwise by its words. A word that means
    /// no label or several is an error that names them; nothing is guessed.
    pub fn resolve(&mut self, index: &Index) -> Res<()> {
        match self {
            Cond::All(c) | Cond::Any(c) => c.iter_mut().try_for_each(|c| c.resolve(index)),
            Cond::Not(c) => c.resolve(index),
            Cond::Label { named, text, id } => {
                if let Some(l) = id.as_deref().and_then(|i| index.get(i)) {
                    *text = l.name.clone();
                    return Ok(());
                }
                match index.resolve(text, named.branch()) {
                    Resolved::One(found) => {
                        *text = index
                            .get(&found)
                            .map(|l| l.name.clone())
                            .unwrap_or_default();
                        *id = Some(found);
                        Ok(())
                    }
                    Resolved::Many(ids) => Err(format!(
                        "«{text}» — це кілька міток: {}. Вибери одну зі списку.",
                        ids.iter()
                            .filter_map(|i| index.get(i))
                            .map(|l| match &l.hint {
                                Some(h) => format!("{} ({h})", l.name),
                                None => l.name.clone(),
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                    Resolved::None => Err(match named.branch() {
                        Some(b) => format!("у «{b}» немає мітки «{text}»"),
                        None => format!("немає мітки «{text}»"),
                    }),
                }
            }
            _ => Ok(()),
        }
    }

    /// Every label the condition names (resolved ones).
    pub fn label_ids(&self) -> Vec<String> {
        match self {
            Cond::All(c) | Cond::Any(c) => c.iter().flat_map(Cond::label_ids).collect(),
            Cond::Not(c) => c.label_ids(),
            Cond::Label { id: Some(id), .. } => vec![id.clone()],
            _ => vec![],
        }
    }
}

/// The files of a label (see the module's note), as SQL over the file `f.id`.
pub fn member_sql(proposals: bool) -> String {
    format!(
        "f.id IN (SELECT m.file_id FROM file_labels m JOIN labels ml ON ml.id=m.label_id
         WHERE m.label_id=? AND m.value>0 AND (m.user_id IS NULL OR m.user_id={USER}){}
         AND NOT EXISTS (SELECT 1 FROM file_labels v WHERE v.file_id=m.file_id AND v.label_id=m.label_id
             AND v.value<0 AND v.provenance='user' AND (v.user_id IS NULL OR v.user_id={USER})))",
        if proposals { "" } else { " AND NOT (ml.service=0 AND m.source='proposal')" }
    )
}

/// The filter's condition with the files of its hidden labels left out.
fn compiled(f: &Filter) -> Res<(String, Vec<Sql>)> {
    let (mut cond, mut params) = compile(&f.cond, f.proposals)?;
    if !f.hide.is_empty() {
        let marks = vec!["?"; f.hide.len()].join(",");
        cond = format!(
            "({cond}) AND NOT EXISTS (SELECT 1 FROM file_labels hl WHERE hl.file_id=f.id AND hl.value>0
             AND hl.label_id IN ({marks}))"
        );
        params.extend(f.hide.iter().map(|h| Sql::Text(h.clone())));
    }
    Ok((cond, params))
}

/// A condition as SQL over the file `f`, with its parameters. Every label must be resolved first.
pub fn compile(c: &Cond, proposals: bool) -> Res<(String, Vec<Sql>)> {
    let mut params = Vec::new();
    let sql = sql(c, proposals, &mut params)?;
    Ok((sql, params))
}

fn sql(c: &Cond, proposals: bool, p: &mut Vec<Sql>) -> Res<String> {
    Ok(match c {
        Cond::All(cs) | Cond::Any(cs) => {
            let all = matches!(c, Cond::All(_));
            if cs.is_empty() {
                return Ok(if all { "1" } else { "0" }.into());
            }
            let parts = cs
                .iter()
                .map(|c| sql(c, proposals, p))
                .collect::<Res<Vec<_>>>()?;
            format!("({})", parts.join(if all { " AND " } else { " OR " }))
        }
        Cond::Not(c) => format!("NOT {}", sql(c, proposals, p)?),
        Cond::Label { id, text, .. } => {
            let id = id
                .as_ref()
                .ok_or_else(|| format!("мітку «{text}» ще не знайдено"))?;
            p.push(Sql::Text(id.clone()));
            member_sql(proposals)
        }
        Cond::Kind(kinds) => {
            let marks = vec!["?"; kinds.len()].join(",");
            p.extend(kinds.iter().map(|k| Sql::Text(k.clone())));
            format!("f.kind IN ({marks})")
        }
        Cond::Date { from, to } => {
            let mut parts = vec!["f.taken_at IS NOT NULL".to_string()];
            if let Some(f) = from {
                parts.push(format!("substr(f.taken_at,1,{})>=?", f.len()));
                p.push(Sql::Text(f.clone()));
            }
            if let Some(t) = to {
                parts.push(format!("substr(f.taken_at,1,{})<=?", t.len()));
                p.push(Sql::Text(t.clone()));
            }
            format!("({})", parts.join(" AND "))
        }
        Cond::Near { lat, lon, km } => {
            p.extend([Sql::Real(*lat), Sql::Real(*lon), Sql::Real(*km)]);
            "coalesce(skrynia_km(json_extract(f.extra,'$.gps[0]'),json_extract(f.extra,'$.gps[1]'),?,?)<=?,0)"
                .into()
        }
        Cond::Text(t) => {
            // Files already read are found by the text index; files not read yet by their folder and name.
            let words: Vec<String> = t
                .split_whitespace()
                .map(|w| format!("\"{}\"*", w.replace('"', "")))
                .collect();
            p.push(Sql::Text(words.join(" ")));
            p.push(Sql::Text(format!("%{}%", t.replace(['%', '_'], ""))));
            "(f.id IN (SELECT file_id FROM search WHERE search MATCH ?) OR (f.id NOT IN (SELECT file_id FROM search) \
             AND EXISTS (SELECT 1 FROM origins o WHERE o.file_id=f.id AND o.rel LIKE ?)))"
                .into()
        }
        Cond::Unknown(_) => "0".into(),
    })
}

/// Distance in km on the Earth's surface between two points (degrees).
pub fn km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let r = 6371.0088;
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * r * a.sqrt().min(1.0).asin()
}

/// Teach a connection the distance function the filter uses.
pub fn register(con: &Connection) -> Res<()> {
    con.create_scalar_function(
        "skrynia_km",
        4,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| {
            let mut v = [0.0; 4];
            for (i, x) in v.iter_mut().enumerate() {
                match ctx.get::<Option<f64>>(i)? {
                    Some(f) => *x = f,
                    None => return Ok(None),
                }
            }
            Ok(Some(km(v[0], v[1], v[2], v[3])))
        },
    )
    .map_err(err)
}

/// The order of the files shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Newest,
    Oldest,
}

impl Sort {
    pub fn parse(s: Option<&str>) -> Sort {
        match s {
            Some("oldest") => Sort::Oldest,
            _ => Sort::Newest,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Sort::Newest => "newest",
            Sort::Oldest => "oldest",
        }
    }

    /// SQL `ORDER BY` over the file `f`: one date for each file, the best known one (when it was taken),
    /// and until the file is read its time on the disk it came from, so a file being read does not jump.
    pub fn order_sql(self) -> String {
        match self {
            Sort::Newest => format!("{WHEN_SQL} DESC, f.id"),
            Sort::Oldest => format!("{WHEN_SQL}, f.id"),
        }
    }
}

/// SQL over the file `f`: the date a file is sorted and grouped by (ISO text). When it was taken, and until
/// the file is read its time on the disk it came from, else when it came into the archive.
pub const WHEN_SQL: &str =
    "coalesce(f.taken_at,(SELECT min(o.mtime) FROM origins o WHERE o.file_id=f.id),f.added_at)";

/// A filter to run: the condition, whether the archive's open proposals count, the order.
#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    pub cond: Cond,
    pub proposals: bool,
    pub sort: Sort,
    /// Labels whose files are left out (a label set not to show everywhere, 18+ while it is hidden). Not
    /// part of a saved slice: the window works it out each time.
    pub hide: Vec<String>,
}

impl Filter {
    /// `{"filter": {...}, "proposals": false, "sort": "newest"}` (the window's JSON and a slice's fields).
    pub fn from_json(v: &Value) -> Res<Filter> {
        Ok(Filter {
            cond: Cond::from_json(v.get("filter").ok_or("у зрізі немає фільтра")?)?,
            proposals: v.get("proposals").and_then(Value::as_bool).unwrap_or(false),
            sort: Sort::parse(v.get("sort").and_then(Value::as_str)),
            hide: Vec::new(),
        })
    }

    pub fn to_json(&self, links: bool) -> Value {
        json!({"filter": self.cond.to_json(links), "proposals": self.proposals, "sort": self.sort.as_str()})
    }
}

/// One page of the files a filter finds, and how many it finds in all.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub total: i64,
    pub ids: Vec<String>,
    /// each file's date as it is sorted by (`WHEN_SQL`), beside `ids`
    pub whens: Vec<Option<String>>,
}

/// Run a resolved filter: files not in the trash, in its order.
pub fn run(con: &Connection, f: &Filter, limit: usize, offset: usize) -> Res<Page> {
    register(con)?;
    let (cond, params) = compiled(f)?;
    let base = format!("FROM files f WHERE f.trashed_at IS NULL AND {cond}");
    let total: i64 = con
        .query_row(
            &format!("SELECT COUNT(*) {base}"),
            rusqlite::params_from_iter(params.iter()),
            |r| r.get(0),
        )
        .map_err(err)?;
    let mut all = params.clone();
    all.push(Sql::Integer(limit as i64));
    all.push(Sql::Integer(offset as i64));
    let mut st = con
        .prepare(&format!(
            "SELECT f.id, {WHEN_SQL} {base} ORDER BY {} LIMIT ? OFFSET ?",
            f.sort.order_sql()
        ))
        .map_err(err)?;
    let rows = st
        .query_map(rusqlite::params_from_iter(all.iter()), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    let (ids, whens) = rows.into_iter().unzip();
    Ok(Page { total, ids, whens })
}

/// The months a filter's files fall in (`YYYY-MM` of `WHEN_SQL`, "" for a file with no date), in the
/// filter's order, with how many files each has: the headings of a grid and the years beside it.
pub fn months(con: &Connection, f: &Filter) -> Res<Vec<(String, i64)>> {
    register(con)?;
    let (cond, params) = compiled(f)?;
    let dir = match f.sort {
        Sort::Newest => "DESC",
        Sort::Oldest => "ASC",
    };
    let mut st = con
        .prepare(&format!(
            "SELECT coalesce(substr({WHEN_SQL},1,7),'') AS m, COUNT(*) FROM files f \
             WHERE f.trashed_at IS NULL AND {cond} GROUP BY m ORDER BY m {dir}"
        ))
        .map_err(err)?;
    let rows = st
        .query_map(rusqlite::params_from_iter(params.iter()), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(err)?;
    Ok(rows)
}

/// How many files have a label (as the filter counts them).
pub fn count(con: &Connection, id: &str, proposals: bool) -> Res<i64> {
    con.query_row(
        &format!(
            "SELECT COUNT(*) FROM files f WHERE f.trashed_at IS NULL AND {}",
            member_sql(proposals)
        ),
        [id],
        |r| r.get(0),
    )
    .map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_conditions_and_several_keys_as_all() {
        let v = json!({"all": [
            {"label": "[[Шрайк|Shrike]]", "id": "a"},
            {"not": [{"label": "Шрайк червоний"}, {"person": "Оля"}]},
            {"kind": ["image"], "date": {"from": "2024-05", "to": 2024}},
        ]});
        let c = Cond::from_json(&v).unwrap();
        let Cond::All(parts) = &c else { panic!() };
        assert_eq!(
            parts[0],
            Cond::Label {
                named: Named::Label,
                text: "Шрайк".into(),
                id: Some("a".into())
            }
        );
        assert!(
            matches!(&parts[1], Cond::Not(b) if matches!(**b, Cond::Any(ref x) if x.len() == 2))
        );
        assert!(matches!(&parts[2], Cond::All(x) if x.len() == 2));
        // round trip through the file form
        assert_eq!(Cond::from_json(&c.to_json(true)).unwrap(), c);
    }

    #[test]
    fn refuses_what_it_does_not_know() {
        assert!(Cond::from_json(&json!({"label": "x", "nested": true}))
            .unwrap_err()
            .contains("nested"));
        assert!(Cond::from_json(&json!({"date": {"from": "17.05.2024"}})).is_err());
        assert!(Cond::from_json(&json!({"kind": []})).is_err());
        assert!(Cond::from_json(&json!({"near": {"lat": 95, "lon": 1, "km": 1}})).is_err());
        assert!(Cond::from_json(&json!({"id": "x", "kind": ["image"]})).is_err());
    }

    #[test]
    fn distance() {
        // Kyiv to Lviv is about 470 km
        let d = km(50.4501, 30.5234, 49.8397, 24.0297);
        assert!((460.0..480.0).contains(&d), "{d}");
        assert_eq!(km(1.0, 1.0, 1.0, 1.0), 0.0);
    }
}
