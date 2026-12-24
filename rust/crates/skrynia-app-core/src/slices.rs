//! The label filter, label aliases and saved slices for the window. The filter reads on a reading
//! connection; aliases and slices are files in the space's service folder, written whole or not at all.
//! An alias is also kept in the archive for the user (schema 9's `label_aliases`), through the writer in
//! the user's line; the window calls all of this off its own thread.

use rusqlite::Connection;
use serde_json::{json, Value};
use skrynia_slices::filter::{self, Filter};
use skrynia_slices::find::{Hit, Query, Tier};
use skrynia_slices::labels::{self, Index};
use skrynia_slices::{fold, notes, slices};
use skrynia_store::{upgrade, Priority};

use crate::browse::{hit, HIT};
use crate::merge;
use crate::{err, Core, Res};

fn index(core: &Core, con: &Connection) -> Res<Index> {
    Index::load(con, &core.data)
}

/// How many files a label has, and how many more the archive only proposes (open proposals, such as the
/// members of an event nobody has looked at yet).
fn counts(con: &Connection, id: &str) -> Res<(i64, i64)> {
    let files = filter::count(con, id, false)?;
    Ok((files, filter::count(con, id, true)? - files))
}

fn shown(l: &labels::Label, alias: Option<&str>, files: i64, proposed: i64) -> Value {
    json!({
        "id": l.id, "name": l.name, "alias": alias, "hint": l.hint, "twins": l.twins.len(),
        "files": files, "proposed": proposed,
    })
}

/// Labels for what the user is typing (names and aliases), with how many files each has and how many more
/// are only proposed. Labels have no types, so none is shown. A label with no files and no proposals goes
/// to the end; nothing is hidden or deleted. `branch`: only labels linked under «Люди», «Місця» and so on.
pub fn suggest(core: &Core, text: &str, branch: Option<&str>, limit: usize) -> Res<Vec<Value>> {
    let con = core.reader()?;
    let index = index(core, &con)?;
    let mut found = Vec::new();
    for (hit, l, alias) in index.suggest_hits(text, branch, (limit * 4).max(40)) {
        let (files, proposed) = counts(&con, &l.id)?;
        let mut v = shown(l, alias, files, proposed);
        // typed whole or from its start (by name, alias or the other alphabet): Enter may take it
        v["start"] = json!(hit.from_start());
        found.push((files == 0 && proposed == 0, v));
    }
    // labels with files of their own first; a label that is only proposed never leads the list
    found.sort_by_key(|(empty, v)| (*empty, v["files"].as_i64().unwrap_or(0) == 0));
    let mut out: Vec<Value> = found.into_iter().map(|(_, v)| v).collect();
    // the archive's folders, by name: «Шрайк» finds the files of the folder Шрайк (matched as labels are)
    if let Some(q) = Query::new(text.trim()) {
        let mut st = con
            .prepare(
                "SELECT l.id, l.name FROM labels l JOIN label_details d ON d.id=l.id
                 JOIN labels p ON p.id=d.parent_id
                 WHERE l.service=1 AND l.role='facet' AND p.name='Папка'",
            )
            .map_err(err)?;
        let rows: Vec<(String, String)> = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(err)?
            .collect::<Result<_, _>>()
            .map_err(err)?;
        let mut folders: Vec<(Hit, Value)> = Vec::new();
        for (id, name) in rows {
            let Some(hit) = q.hit(&name, false) else {
                continue;
            };
            let files = filter::count(&con, &id, false)?;
            if files == 0 {
                continue;
            }
            folders.push((hit, json!({"id": id, "name": name, "hint": "папка", "folder": true,
                "files": files, "proposed": 0, "twins": 0, "start": hit.from_start()})));
        }
        folders.sort_by_key(|(h, _)| h.key());
        // a folder whose name is typed whole comes before labels that are not the whole name
        let f = fold(text.trim());
        let whole = out
            .iter()
            .position(|v| fold(v["name"].as_str().unwrap_or("")) != f)
            .unwrap_or(out.len());
        let (exact, rest): (Vec<_>, Vec<_>) =
            folders.into_iter().partition(|(h, _)| h.tier == Tier::Whole as u8);
        for (i, (_, v)) in exact.into_iter().enumerate() {
            out.insert(whole + i, v);
        }
        out.extend(rest.into_iter().map(|(_, v)| v));
    }
    out.truncate(limit);
    Ok(out)
}

/// Every label, for the «Ще…» panel and the most-used chips: the ones with the most files first, then by name.
/// Labels with no files and no proposals go to the end; nothing is hidden.
pub fn all(core: &Core) -> Res<Vec<Value>> {
    let con = core.reader()?;
    let index = index(core, &con)?;
    let mut found = Vec::with_capacity(index.labels.len());
    for l in &index.labels {
        let (files, proposed) = counts(&con, &l.id)?;
        found.push((
            files,
            proposed,
            fold(&l.name),
            shown(l, None, files, proposed),
        ));
    }
    found.sort_by(|a, b| {
        let empty = |x: &(i64, i64, String, Value)| x.0 == 0 && x.1 == 0;
        empty(a)
            .cmp(&empty(b))
            .then(b.0.cmp(&a.0))
            .then_with(|| a.2.cmp(&b.2))
    });
    Ok(found.into_iter().map(|(.., v)| v).collect())
}

/// Labels with the same name that the user sees (left from the old typed labels, such as two «Я»), each
/// group with its labels' files and the label each is most linked to. Groups the user called different
/// are left out. Only a proposal: [`merge`] runs when the user presses it.
pub fn twins(core: &Core) -> Res<Vec<Value>> {
    let con = core.reader()?;
    let index = index(core, &con)?;
    let distinct = merge::distinct(&con);
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for l in index.labels.iter().filter(|l| !l.twins.is_empty()) {
        if !seen.insert(l.id.clone()) {
            continue;
        }
        let mut ids = vec![l.id.clone()];
        ids.extend(l.twins.iter().cloned());
        seen.extend(ids.iter().cloned());
        let all_distinct = ids.iter().enumerate().all(|(i, a)| {
            ids[i + 1..]
                .iter()
                .all(|b| distinct.contains(&merge::pair(a, b)))
        });
        if all_distinct {
            continue;
        }
        let mut group = Vec::new();
        for id in &ids {
            if let Some(t) = index.get(id) {
                let (files, proposed) = counts(&con, id)?;
                let mut v = shown(t, None, files, proposed);
                // a cover for the card: the first of its files (or proposed files) with a picture
                let cover = con
                    .prepare("SELECT file_id FROM file_labels WHERE label_id=? AND value>0 ORDER BY updated_at LIMIT 12")
                    .and_then(|mut st| {
                        st.query_map([id], |r| r.get::<_, String>(0))?
                            .collect::<rusqlite::Result<Vec<_>>>()
                    })
                    .unwrap_or_default()
                    .iter()
                    .find_map(|f| crate::browse::thumb(&con, f));
                v["thumb"] = json!(cover);
                group.push(v);
            }
        }
        group.sort_by_key(|v| -v["files"].as_i64().unwrap_or(0));
        out.push(json!({"name": l.name, "labels": group}));
    }
    out.sort_by_key(|g| fold(g["name"].as_str().unwrap_or("")));
    Ok(out)
}

/// The user merges labels of one name into one: the label with the most files stays, the others' files,
/// words and notes go to it (see [`merge::merge`]). Returns the label that stayed.
pub fn merge(core: &Core, ids: &[String], name: Option<&str>) -> Res<Value> {
    if ids.len() < 2 {
        return Err("для об'єднання потрібні дві мітки".into());
    }
    let name = name.map(str::trim).filter(|n| !n.is_empty()).map(str::to_owned);
    if let Some(n) = &name {
        // a name of another label would make two labels of one name: he picks another
        let con = core.reader()?;
        let taken: Vec<String> = con
            .prepare("SELECT id FROM label_details WHERE coalesce(parent_id,0)=0 AND name=?")
            .and_then(|mut st| st.query_map([n], |r| r.get(0))?.collect())
            .map_err(err)?;
        if taken.iter().any(|t| !ids.contains(t)) {
            return Err(format!("Мітка «{n}» вже є. Дай іншу назву або вибери одну з міток, що зливаються."));
        }
    }
    let before = {
        let con = core.reader()?;
        let index = index(core, &con)?;
        ids.iter()
            .map(|id| {
                index
                    .get(id)
                    .map(|_| {
                        (
                            id.clone(),
                            index
                                .notes
                                .of(id)
                                .map(|n| (n.path.clone(), n.aliases.clone())),
                        )
                    })
                    .ok_or_else(|| "такої мітки вже немає".to_string())
            })
            .collect::<Res<Vec<_>>>()?
    };
    let list = ids.to_vec();
    let keep = core
        .writer()
        .submit(Priority::User, move |con| merge::merge(con, &list, name.as_deref()))
        .wait()
        .map_err(err)?;
    // the words in the merged labels' notes go to the label that stayed; their notes move aside, kept
    for (id, note) in before {
        let Some((path, words)) = note else { continue };
        if id == keep {
            continue;
        }
        let con = core.reader()?;
        for w in words {
            let _ = add_alias_in(core, &con, &keep, &w);
        }
        merge::set_note_aside(&path);
    }
    label(core, &keep)
}

fn add_alias_in(core: &Core, con: &Connection, id: &str, alias: &str) -> Res<()> {
    labels::add_alias(con, &core.data, id, alias)?;
    let (lid, word) = (id.to_string(), alias.trim().to_string());
    core.writer()
        .submit(Priority::User, move |con| {
            upgrade::add_alias(con, &lid, &word, labels::USER)
        })
        .wait()
        .map_err(err)
}

/// The user says labels of one name are different: they are not proposed again.
pub fn distinct(core: &Core, ids: &[String]) -> Res<()> {
    let list = ids.to_vec();
    core.writer()
        .submit(Priority::User, move |con| merge::mark_distinct(con, &list))
        .wait()
        .map_err(err)
}

/// One label with its aliases (and where each is written), its description and its note.
pub fn label(core: &Core, id: &str) -> Res<Value> {
    let con = core.reader()?;
    let index = index(core, &con)?;
    let l = index.get(id).ok_or("такої мітки немає")?;
    let mut v = l.to_json();
    v["note"] = json!(index.notes.of(id).map(|n| n.path.display().to_string()));
    let (files, proposed) = counts(&con, id)?;
    v["files"] = json!(files);
    v["proposed"] = json!(proposed);
    Ok(v)
}

/// The user gives a label one more word (written into its note).
pub fn add_alias(core: &Core, id: &str, alias: &str) -> Res<Value> {
    let con = core.reader()?;
    labels::add_alias(&con, &core.data, id, alias)?;
    // the archive keeps the same word for the user too (schema 9's `label_aliases`), so search and the
    // other parts of Скриня find it; the note stays where the user's aliases are written
    let (lid, word) = (id.to_string(), alias.trim().to_string());
    core.writer()
        .submit(Priority::User, move |con| {
            upgrade::add_alias(con, &lid, &word, labels::USER)
        })
        .wait()
        .map_err(err)?;
    label(core, id)
}

/// The user takes a word off a label's note; `still` says the archive keeps that word too.
pub fn remove_alias(core: &Core, id: &str, alias: &str) -> Res<Value> {
    let con = core.reader()?;
    labels::remove_alias(&con, &core.data, id, alias)?;
    let (lid, word) = (id.to_string(), alias.trim().to_string());
    core.writer()
        .submit(Priority::User, move |con| {
            upgrade::remove_alias(con, &lid, &word, labels::USER).map(|_| ())
        })
        .wait()
        .map_err(err)?;
    let mut v = label(core, id)?;
    // another user's copy of the word, or one the note could not take off, still finds the label
    let still = v["aliases"].as_array().is_some_and(|a| {
        a.iter()
            .any(|x| x["text"].as_str().is_some_and(|t| fold(t) == fold(alias)))
    });
    v["still"] = json!(still);
    Ok(v)
}

fn resolved(core: &Core, con: &Connection, v: &Value) -> Res<Filter> {
    let mut f = Filter::from_json(v)?;
    f.cond.resolve(&index(core, con)?)?;
    f.hide = hidden_labels(con, &f.cond.label_ids());
    Ok(f)
}

/// «Ховати 18+»: on until the user turns it off (docs/decisions.md item 15: "on by default").
pub const HIDE_ADULT_KEY: &str = "hide_adult";

pub fn hide_adult(con: &Connection) -> bool {
    con.query_row("SELECT value FROM meta WHERE key=?", [HIDE_ADULT_KEY], |r| r.get::<_, Option<String>>(0))
        .ok()
        .flatten()
        .is_none_or(|v| v != "0")
}

/// The labels whose files a filter leaves out: those set not to show everywhere and, while «Ховати 18+» is
/// on, those set «18+», with the labels under them. A label the filter names itself is not left out.
fn hidden_labels(con: &Connection, named: &[String]) -> Vec<String> {
    let adult = if hide_adult(con) { "OR json_extract(extra, '$.nsfw') = 1" } else { "" };
    let sql = format!(
        "WITH RECURSIVE h(id) AS (
           SELECT id FROM label_details WHERE json_extract(extra, '$.hidden') = 1 {adult}
           UNION SELECT l.id FROM label_details l JOIN h ON l.parent_id = h.id)
         SELECT DISTINCT CAST(id AS TEXT) FROM h"
    );
    let Ok(mut st) = con.prepare(&sql) else { return Vec::new() };
    st.query_map([], |r| r.get::<_, String>(0))
        .map(|rows| rows.flatten().filter(|id| !named.contains(id)).collect())
        .unwrap_or_default()
}

/// Run a filter (`{"filter": …, "proposals": false, "sort": "newest"}`): how many files it finds, a page
/// of them, and in `query` the same query with every label found (by id, with its current name).
pub fn run(core: &Core, v: &Value, limit: usize, offset: usize) -> Res<Value> {
    let con = core.reader()?;
    let f = resolved(core, &con, v)?;
    let page = filter::run(&con, &f, limit, offset)?;
    let files = hits(core, &page.ids, &page.whens)?;
    // the months the files fall in, for the grid's headings and the years at its side (with the first page)
    let months: Vec<Value> = if offset == 0 {
        filter::months(&con, &f)?
            .into_iter()
            .map(|(m, n)| json!({"m": m, "n": n}))
            .collect()
    } else {
        Vec::new()
    };
    // each label of the query with its own files, so a filter that finds nothing says why
    let index = index(core, &con)?;
    let mut parts = Vec::new();
    for id in f.cond.label_ids() {
        if let Some(l) = index.get(&id) {
            let (files, proposed) = counts(&con, &id)?;
            parts.push(shown(l, None, files, proposed));
        }
    }
    Ok(json!({"total": page.total, "files": files, "query": f.to_json(false), "parts": parts, "months": months}))
}

/// The first `limit` files of a filter (from `offset`), as ids with the date each is sorted by, with how
/// many it finds in all and, with the first page, the months they fall in: what [`crate::many`] puts
/// together from several spaces before it reads the tiles of the files it shows.
pub fn run_ids(
    core: &Core,
    v: &Value,
    limit: usize,
    offset: usize,
) -> Res<(i64, Vec<String>, Vec<Option<String>>, Vec<(String, i64)>)> {
    let con = core.reader()?;
    let f = resolved(core, &con, v)?;
    let page = filter::run(&con, &f, limit, offset)?;
    let months = if offset == 0 { filter::months(&con, &f)? } else { Vec::new() };
    Ok((page.total, page.ids, page.whens, months))
}

/// The tiles of these files, each with the date it is sorted by.
pub fn hits(core: &Core, ids: &[String], whens: &[Option<String>]) -> Res<Vec<Value>> {
    let con = core.reader()?;
    let mut st = con.prepare(&format!("{HIT} WHERE f.id=?")).map_err(err)?;
    let mut files = Vec::with_capacity(ids.len());
    for (id, when) in ids.iter().zip(whens) {
        let mut h = st.query_row([id], |r| hit(&con, r)).map_err(err)?;
        h["when"] = json!(when);
        files.push(h);
    }
    Ok(files)
}

/// The saved slices, by name; a file that cannot be read is listed with its error.
pub fn list(core: &Core) -> Vec<Value> {
    slices::list(&core.data)
        .into_iter()
        .map(|s| match s {
            Ok(s) => json!({"file": s.file, "name": s.name, "description": s.description()}),
            Err(e) => json!({"error": e}),
        })
        .collect()
}

/// One saved slice: its name and description, and its query (`filter`, `proposals`, `sort`, so the answer
/// itself can be run), with its labels found where they can be (a label that is gone is reported in
/// `error`, and the filter comes as it is written).
pub fn open(core: &Core, file: &str) -> Res<Value> {
    let s = slices::open(&core.data, file)?;
    let raw = s.filter()?;
    let con = core.reader()?;
    let mut f = raw.clone();
    let error = f.cond.resolve(&index(core, &con)?).err();
    let mut v = if error.is_some() {
        raw.to_json(false)
    } else {
        f.to_json(false)
    };
    v["file"] = json!(s.file);
    v["name"] = json!(s.name);
    v["description"] = json!(s.description());
    v["error"] = json!(error);
    Ok(v)
}

/// Save a filter as a slice: a new one (a name already taken is refused), or over `over`.
/// `before`: the slice's file as it was, when saved over one, so «Скасувати» can put it back.
pub fn save(core: &Core, name: &str, v: &Value, over: Option<&str>) -> Res<Value> {
    let con = core.reader()?;
    let f = resolved(core, &con, v)?;
    let before = match over {
        Some(file) => Some(slices::text(&core.data, file)?),
        None => None,
    };
    let s = slices::save(&core.data, name, &f, over)?;
    Ok(json!({"file": s.file, "name": s.name, "before": before}))
}

/// Delete a slice; it is kept aside so [`restore`] can bring it back. Returns what to pass to it.
pub fn delete(core: &Core, file: &str) -> Res<Value> {
    let kept = slices::delete(&core.data, file)?;
    Ok(json!({"kept": kept}))
}

/// Bring a deleted slice back.
pub fn restore(core: &Core, kept: &str) -> Res<Value> {
    let s = slices::restore(&core.data, kept)?;
    Ok(json!({"file": s.file, "name": s.name}))
}

/// A slice's file back as it was before a save.
pub fn put_back(core: &Core, file: &str, text: &str) -> Res<Value> {
    let s = slices::put_back(&core.data, file, text)?;
    Ok(json!({"file": s.file, "name": s.name}))
}

/// A slice under a new name (its file follows the name).
pub fn rename(core: &Core, file: &str, name: &str) -> Res<Value> {
    let s = slices::rename(&core.data, file, name)?;
    Ok(json!({"file": s.file, "name": s.name}))
}

/// Notes that could not be used (shown, nothing changed), and where the notes and slices live.
pub fn warnings(core: &Core) -> Res<Value> {
    let con = core.reader()?;
    let index = index(core, &con)?;
    Ok(json!({
        "warnings": index.warnings,
        "notes": notes::dir(&core.data).display().to_string(),
        "slices": slices::dir(&core.data).display().to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use skrynia_store::labels::{assign, label_id, Assign, Scope};

    #[test]
    fn filter_run_save_open() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open_or_create(dir.path()).unwrap();
        let (a, b) = core
            .writer()
            .submit(skrynia_store::Priority::User, |con| {
                let mut ids = Vec::new();
                for n in 1..=3 {
                    let id = format!("{n:064x}");
                    con.execute(
                        "INSERT INTO files(id,size,kind,taken_at,added_at) VALUES(?,1,'image',?,'2026-01-01')",
                        params![id, format!("2024-0{n}-01T10:00:00")],
                    )?;
                    ids.push(id);
                }
                let a = label_id(con, "tag", "Карпати", None, None, Some(1), Scope::Own)?;
                let b = label_id(con, "tag", "Петро", None, None, Some(1), Scope::Own)?;
                let user = Assign { statement_source: Some("set"), attribution: Some("user"), ..Default::default() };
                for f in &ids {
                    assign(con, f, &a, "user", &user)?;
                }
                assign(con, &ids[0], &b, "user", &user)?;
                Ok((a, b))
            })
            .wait()
            .unwrap();
        let shown = add_alias(&core, &a, "Karpaty").unwrap();
        assert_eq!(
            shown["aliases"],
            json!([{"text": "Karpaty", "in": "note"}]),
            "one word, shown once"
        );
        let in_archive =
            |w: &str| -> i64 {
                core.reader().unwrap().query_row(
                "SELECT COUNT(*) FROM label_aliases WHERE label_id=? AND user_id=1 AND alias=?",
                params![a, w], |r| r.get(0)).unwrap()
            };
        assert_eq!(in_archive("Karpaty"), 1);
        add_alias(&core, &a, "Карпатські гори").unwrap();
        let gone = remove_alias(&core, &a, "Карпатські гори").unwrap();
        assert_eq!(gone["still"], false);
        assert_eq!(in_archive("Карпатські гори"), 0);
        assert_eq!(suggest(&core, "karp", None, 5).unwrap()[0]["files"], 3);
        let q = json!({"filter": {"all": [{"label": "Karpaty"}, {"not": {"label": "петро"}}]}, "sort": "oldest"});
        let r = run(&core, &q, 10, 0).unwrap();
        assert_eq!(r["total"], 2);
        assert_eq!(r["files"][0]["taken_at"], "2024-02-01T10:00:00");
        assert_eq!(
            r["query"]["filter"]["all"][0],
            json!({"label": "Карпати", "id": a})
        );
        let saved = save(&core, "Карпати без Петра", &q, None).unwrap();
        assert_eq!(list(&core)[0]["name"], "Карпати без Петра");
        let opened = open(&core, saved["file"].as_str().unwrap()).unwrap();
        assert_eq!(opened["filter"]["all"][1]["not"]["id"], json!(b));
        assert_eq!(run(&core, &opened, 10, 0).unwrap()["total"], 2);
        assert!(label(&core, &a).unwrap()["note"]
            .as_str()
            .unwrap()
            .ends_with("Карпати.md"));
    }

    /// Two «Я» left from the old typed labels: no types shown, the event's open proposals counted apart,
    /// a merge only when asked, «Це різні» remembered.
    #[test]
    fn same_name_labels_are_a_merge_the_user_confirms() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open_or_create(dir.path()).unwrap();
        let (me, ev, vector) = core
            .writer()
            .submit(skrynia_store::Priority::User, |con| {
                let mut ids = Vec::new();
                for n in 1..=5 {
                    let id = format!("{n:064x}");
                    con.execute(
                        "INSERT INTO files(id,size,kind,taken_at,added_at) VALUES(?,1,'image',?,'2026-01-01')",
                        params![id, format!("2024-0{n}-01T10:00:00")],
                    )?;
                    ids.push(id);
                }
                let me = label_id(con, "entity", "Я", None, None, Some(1), Scope::Own)?;
                let ev = label_id(con, "event", "Я", None, None, None, Scope::Own)?;
                let vector = label_id(con, "tag", "Вектор", None, None, Some(1), Scope::Own)?;
                let _empty = label_id(con, "tag", "Ялинка", None, None, Some(1), Scope::Own)?;
                let _oct = label_id(con, "event", "11 жовтня 2021", None, None, None, Scope::Own)?;
                let full = label_id(con, "tag", "Ялта", None, None, Some(1), Scope::Own)?;
                let user = Assign { statement_source: Some("set"), attribution: Some("user"), ..Default::default() };
                for f in &ids[..3] {
                    assign(con, f, &me, "user", &user)?;
                }
                assign(con, &ids[0], &full, "user", &user)?;
                assign(con, &ids[4], &vector, "user", &user)?;
                let model = Assign { model: "events", confidence: 0.7, ..Default::default() };
                for f in &ids[2..4] {
                    assign(con, f, &ev, "model", &model)?;
                }
                upgrade::add_alias(con, &ev, "Я сам", labels::USER)?;
                Ok((me, ev, vector))
            })
            .wait()
            .unwrap();

        let hints = suggest(&core, "я", None, 10).unwrap();
        let names: Vec<&str> = hints.iter().map(|h| h["name"].as_str().unwrap()).collect();
        assert!(
            !names.contains(&"11 жовтня 2021"),
            "a letter inside a word is not a match: {names:?}"
        );
        assert_eq!(
            names.last(),
            Some(&"Ялинка"),
            "a label with nothing on it goes last: {names:?}"
        );
        for h in &hints {
            assert!(
                h.get("type").is_none() && h.get("branch").is_none(),
                "no types shown: {h}"
            );
        }
        let event = hints.iter().find(|h| h["id"] == json!(ev)).unwrap();
        assert_eq!(
            (event["files"].as_i64(), event["proposed"].as_i64()),
            (Some(0), Some(2))
        );
        assert_eq!(event["twins"], 1);

        // a filter that finds nothing says what each label has
        let q = json!({"filter": {"all": [{"label": "Вектор", "id": vector}, {"any": [{"label": "Я", "id": me}]}]}});
        let r = run(&core, &q, 10, 0).unwrap();
        assert_eq!(r["total"], 0);
        assert_eq!(r["parts"].as_array().unwrap().len(), 2);
        assert_eq!(r["parts"][1]["files"], 3);

        let groups = twins(&core).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(
            groups[0]["labels"][0]["id"],
            json!(me),
            "the label with more files first"
        );

        // «Це різні» is remembered; the pair is not proposed again
        distinct(&core, &[me.clone(), ev.clone()]).unwrap();
        assert!(twins(&core).unwrap().is_empty());

        // a merge the user asks for: the label with more files stays, words go along, nothing else merges
        let kept = merge(&core, &[ev.clone(), me.clone()], None).unwrap();
        assert_eq!(kept["id"], json!(me));
        assert_eq!(kept["name"], "Я");
        assert_eq!(kept["files"], 3);
        assert!(kept["aliases"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["text"] == "Я сам"));
        let con = core.reader().unwrap();
        let left: i64 = con
            .query_row("SELECT COUNT(*) FROM labels WHERE id=?", [&ev], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(left, 0);
        let logged: i64 = con
            .query_row(
                "SELECT COUNT(*) FROM journal WHERE action='merge' AND entity_id=?",
                [&me],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(logged, 1);
        assert!(suggest(&core, "Вектор", None, 5).unwrap()[0]["files"] == 1);
    }
}
