//! The label filter, label aliases and saved slices for the window. The filter reads on a reading
//! connection; aliases and slices are files in the space's service folder, written whole or not at all.
//! An alias is also kept in the archive for the user (schema 9's `label_aliases`), through the writer in
//! the user's line; the window calls all of this off its own thread.

use rusqlite::Connection;
use serde_json::{json, Value};
use skrynia_slices::filter::{self, Filter};
use skrynia_slices::labels::{self, Index};
use skrynia_slices::{fold, notes, slices};
use skrynia_store::{upgrade, Priority};

use crate::browse::{hit, HIT};
use crate::{err, Core, Res};

fn index(core: &Core, con: &Connection) -> Res<Index> {
    Index::load(con, &core.data)
}

/// Labels for what the user is typing (names and aliases), with how many files each has. `branch`: only
/// «Люди», «Місця» and so on.
pub fn suggest(core: &Core, text: &str, branch: Option<&str>, limit: usize) -> Res<Vec<Value>> {
    let con = core.reader()?;
    let index = index(core, &con)?;
    index
        .suggest(text, branch, limit)
        .into_iter()
        .map(|(l, alias)| {
            Ok(json!({
                "id": l.id, "name": l.name, "alias": alias, "branch": l.branch, "type": l.kind,
                "files": filter::count(&con, &l.id, false)?,
            }))
        })
        .collect()
}

/// One label with its aliases (and where each is written), its description and its note.
pub fn label(core: &Core, id: &str) -> Res<Value> {
    let con = core.reader()?;
    let index = index(core, &con)?;
    let l = index.get(id).ok_or("такої мітки немає")?;
    let mut v = l.to_json();
    v["note"] = json!(index.notes.of(id).map(|n| n.path.display().to_string()));
    v["files"] = json!(filter::count(&con, id, false)?);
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
    Ok(f)
}

/// Run a filter (`{"filter": …, "proposals": false, "sort": "newest"}`): how many files it finds, a page
/// of them, and in `query` the same query with every label found (by id, with its current name).
pub fn run(core: &Core, v: &Value, limit: usize, offset: usize) -> Res<Value> {
    let con = core.reader()?;
    let f = resolved(core, &con, v)?;
    let page = filter::run(&con, &f, limit, offset)?;
    let mut st = con.prepare(&format!("{HIT} WHERE f.id=?")).map_err(err)?;
    let mut files = Vec::with_capacity(page.ids.len());
    for id in &page.ids {
        files.push(st.query_row([id], |r| hit(&con, r)).map_err(err)?);
    }
    Ok(json!({"total": page.total, "files": files, "query": f.to_json(false)}))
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
pub fn save(core: &Core, name: &str, v: &Value, over: Option<&str>) -> Res<Value> {
    let con = core.reader()?;
    let f = resolved(core, &con, v)?;
    let s = slices::save(&core.data, name, &f, over)?;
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
}
