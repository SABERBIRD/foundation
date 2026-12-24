//! The face groups "may be one person" as the window shows them, and the user's statements about them.
//! Nothing here names anyone by itself: a name is only ever the user's word, and the groups are rebuilt
//! after it.

use std::collections::HashMap;

use rusqlite::Connection;
use serde_json::{json, Value};
use skrynia_faces::onnx::Models;
use skrynia_faces::people::{self, FaceRef};
use skrynia_import::import;
use skrynia_store::Priority;

use crate::{err, Core, Res};

fn label_name(con: &Connection, cache: &mut HashMap<String, String>, id: &str) -> String {
    if let Some(n) = cache.get(id) {
        return n.clone();
    }
    let name = con
        .query_row("SELECT name FROM label_details WHERE id=?", [id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap_or_else(|_| "?".into());
    cache.insert(id.to_string(), name.clone());
    name
}

/// What the window needs to show one face: its file as a picture (pictures only; a face from a video
/// shows by its file's name) and the size of that picture, so the face is cut out by its box.
fn face_view(con: &Connection, face: &Value) -> Value {
    let mut v = face.clone();
    let Some(file) = face["file"].as_str() else {
        return v;
    };
    let row: Option<(String, Option<i64>, Option<i64>)> = con
        .query_row(
            "SELECT kind, width, height FROM files WHERE id=?",
            [file],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();
    if let Some((kind, w, h)) = row {
        if kind == "image" {
            v["path"] = json!(import::file_path(con, file)
                .ok()
                .flatten()
                .map(|p| p.display().to_string()));
            v["width"] = json!(w);
            v["height"] = json!(h);
        }
        v["kind"] = json!(kind);
    }
    v["name"] = json!(con
        .query_row(
            "SELECT rel FROM origins WHERE file_id=? ORDER BY id LIMIT 1",
            [file],
            |r| r.get::<_, String>(0)
        )
        .ok()
        .map(|r| r.rsplit(['/', '\\']).next().unwrap_or(&r).to_string()));
    v
}

/// The groups, each with its person's name (if the user named one), the hints "maybe …" with names, and
/// its first `faces` faces ready to show.
pub fn groups(core: &Core, faces: usize) -> Res<Value> {
    // grouping every face is the slowest page there is: kept until the archive changes
    core.memo(&format!("people:{faces}"), || read_groups(core, faces))
}

fn read_groups(core: &Core, faces: usize) -> Res<Value> {
    let con = core.reader()?;
    let mut g = people::groups(&con).map_err(err)?;
    // groups kept from before 2026-12-23 were made with a level raised from random pairs; they are rebuilt
    // once with the model's own level (docs/decisions.md, "Three grouping fixes")
    if let Some(kept) = g["levels"]["same"].as_f64() {
        let model = Models::locate(&core.tools())
            .map(|m| m.levels)
            .unwrap_or_default();
        if (kept - f64::from(model.same)).abs() > 0.001 {
            refresh(core)?;
            g = people::groups(&con).map_err(err)?;
        }
    }
    let mut names = HashMap::new();
    let mut out = Vec::new();
    for (n, grp) in g["groups"].as_array().into_iter().flatten().enumerate() {
        let all = grp["faces"].as_array().cloned().unwrap_or_default();
        let person = grp["person"]
            .as_str()
            .map(|p| label_name(&con, &mut names, p));
        let hints: Vec<Value> = grp["hints"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|h| {
                json!({
                    "name": label_name(&con, &mut names, h["label"].as_str().unwrap_or("")),
                    "similarity": h["similarity"],
                })
            })
            .collect();
        out.push(json!({
            "number": n + 1,
            "person": person,
            "count": all.len(),
            "proposals": grp["proposals"].as_array().map_or(0, Vec::len),
            "hints": hints,
            "faces": all.iter().take(faces).map(|f| face_view(&con, f)).collect::<Vec<_>>(),
        }));
    }
    // what the tab says while there are no groups yet: is the model there, how many pictures wait
    let data = &core.tools();
    let model = skrynia_faces::onnx::Models::locate(data)
        .ok()
        .filter(|_| skrynia_ocr::onnx::runtime_path(data).is_file())
        .map(|m| m.name);
    let waiting: i64 = con
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE kind=? AND state IN ('queued','running')",
            [skrynia_faces::job::KIND],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let pictures: i64 = con
        .query_row(
            "SELECT COUNT(*) FROM files WHERE kind='image' AND trashed_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    Ok(json!({
        "faces": g["faces"],
        "small": g["small"],
        "groups": out,
        "model": model,
        "waiting": waiting,
        "pictures": pictures,
    }))
}

fn group_faces(con: &Connection, number: usize) -> Res<Vec<FaceRef>> {
    let g = people::groups(con).map_err(err)?;
    let group = g["groups"]
        .as_array()
        .and_then(|a| a.get(number.wrapping_sub(1)))
        .ok_or_else(|| format!("немає групи {number}: список облич змінився, онови його"))?;
    Ok(group["faces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(FaceRef::from_json)
        .collect())
}

/// Rebuild the groups after the user's word (with the installed model's levels, or the defaults).
fn refresh(core: &Core) -> Res<Value> {
    let levels = Models::locate(&core.tools())
        .map(|m| m.levels)
        .unwrap_or_default();
    let s = people::refresh(core.writer(), &core.reader()?, levels).map_err(err)?;
    Ok(json!({"groups": s.groups, "named_groups": s.named_groups, "proposals": s.proposals}))
}

/// The user says: the faces of group `number` are `name`. The statement goes first in the writer's line.
pub fn name_group(core: &Core, number: usize, name: &str) -> Res<Value> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("ім'я порожнє".into());
    }
    let refs = group_faces(&core.reader()?, number)?;
    if refs.is_empty() {
        return Err("у групі немає облич".into());
    }
    let n = refs.len();
    core.writer()
        .submit(Priority::User, move |con| {
            people::name_faces(con, &refs, &name)
        })
        .wait()
        .map_err(err)?;
    let mut out = refresh(core)?;
    out["named"] = json!(n);
    Ok(out)
}

/// The user says: this face (of group `number`, at `position`) is not the group's person.
pub fn not_person(core: &Core, number: usize, position: usize) -> Res<Value> {
    let con = core.reader()?;
    let g = people::groups(&con).map_err(err)?;
    let group = &g["groups"][number.wrapping_sub(1)];
    let label = group["person"]
        .as_str()
        .ok_or("у групи немає імені")?
        .to_string();
    let face = FaceRef::from_json(&group["faces"][position]).ok_or("такого обличчя немає")?;
    core.writer()
        .submit(Priority::User, move |con| {
            people::not_person(con, &face, &label)
        })
        .wait()
        .map_err(err)?;
    refresh(core)
}
