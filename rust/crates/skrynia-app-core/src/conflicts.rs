//! Adding files from the window, asking about every clash (docs/decisions.md, «The same file twice»):
//! the files with no clash go in at once; for each other one the window shows both files and asks
//! «Пропустити / Замінити / Зберегти обидва», or, when the content lies in another folder, «Не додавати /
//! Зберегти копію / Додати посиланням». Nothing is replaced, copied or linked without his answer.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_import::import::{self, ImportStats, Origin, Source};
use skrynia_import::places::{self, Taken};
use skrynia_import::trash::Moved;
use skrynia_store::Priority;

use crate::browse::{hit, HIT};
use crate::{err, Core, Res};

pub(crate) fn stats_with_questions(s: &ImportStats) -> Value {
    let mut v = crate::stats_json(s);
    v["questions"] = Value::Array(s.questions.iter().map(|q| q.to_json()).collect());
    v
}

/// A folder of the archive in his words: «Фото › 2020 › Карпати», the top is «Архів».
pub fn folder_words(rel: &str) -> String {
    let dir = rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    if dir.is_empty() {
        "Архів".into()
    } else {
        dir.split('/').collect::<Vec<_>>().join(" › ")
    }
}

fn s<'a>(q: &'a Value, k: &str) -> &'a str {
    q[k].as_str().unwrap_or("")
}

fn iso_local(ts: f64) -> Option<String> {
    chrono::DateTime::from_timestamp(ts as i64, 0).map(|d| {
        d.with_timezone(&chrono::Local)
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string()
    })
}

/// Both files of a question as cards, with what differs: `{existing, new, look}`. `look` says how the
/// two pictures compare: `same_picture` (the same pixels, other bytes), `similar`, `different`, or null
/// when it cannot be told (not pictures, or not read yet).
pub fn cards(core: &Core, q: &Value) -> Res<Value> {
    let con = core.reader()?;
    let source = PathBuf::from(s(q, "source"));
    let kind = s(q, "kind");
    let existing_id = s(q, "existing");
    let existing_place = if kind == "name" || kind == "same" {
        s(q, "place")
    } else {
        s(q, "existing_place")
    };
    let mut existing = if existing_id.is_empty() {
        // a file on disk the archive does not know
        let (vid, root) = import::volume_path(&con, None).map_err(err)?;
        let _ = vid;
        let disk = root.join(existing_place);
        let meta = std::fs::metadata(&disk).ok();
        json!({
            "name": existing_place.rsplit('/').next().unwrap_or(existing_place),
            "size": meta.as_ref().map(|m| m.len()),
            "taken_at": meta.and_then(|m| m.modified().ok()).and_then(|t| {
                t.duration_since(std::time::UNIX_EPOCH).ok().and_then(|d| iso_local(d.as_secs_f64()))
            }),
        })
    } else {
        let mut st = con.prepare(&format!("{HIT} WHERE f.id=?")).map_err(err)?;
        st.query_row([existing_id], |r| hit(&con, r))
            .optional()
            .map_err(err)?
            .unwrap_or(json!({}))
    };
    existing["name"] = json!(existing_place.rsplit('/').next().unwrap_or(existing_place));
    existing["folder"] = json!(folder_words(existing_place));
    if kind == "bin" {
        existing["folder"] = json!("Кошик");
    }

    let ext = source
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    let new_kind = skrynia_import::sniff::kind_of(&skrynia_import::sniff::sniff(&source, &ext));
    let from = source
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut new = json!({
        "name": s(q, "name"),
        "size": q["size"],
        "kind": new_kind,
        "taken_at": q["mtime"].as_f64().and_then(iso_local),
        "from": from,
        "thumb": if new_kind == "image" { Some(source.display().to_string()) } else { None },
    });

    // pictures: their size in pixels and whether they look alike
    let mut look = Value::Null;
    if new_kind == "image" {
        if let Some(a) = std::fs::read(&source)
            .ok()
            .and_then(|b| skrynia_parse::decode::open(&b).ok())
            .map(|p| skrynia_parse::image::analyze(&p))
        {
            new["width"] = json!(a.width);
            new["height"] = json!(a.height);
            let old: Option<(Option<String>, Option<String>)> = con
                .query_row(
                    "SELECT pixel_hash, dhash FROM files WHERE id=?",
                    [existing_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(err)?;
            if let Some((px, dh)) = old {
                look = if px.as_deref() == Some(a.pixel_hash.as_str()) {
                    json!("same_picture")
                } else {
                    match dh.and_then(|d| skrynia_import::dups::hamming(&d, &a.dhash)) {
                        Some(d) if d <= 10 => json!("similar"),
                        Some(_) => json!("different"),
                        None => Value::Null,
                    }
                };
            }
        }
    }
    Ok(json!({"existing": existing, "new": new, "look": look}))
}

/// Check that a question from the window names a file to add and a place inside the archive.
fn checked(q: &Value) -> Res<(PathBuf, String)> {
    let place = s(q, "place");
    let clean = import::place_folder(place).map_err(err)?;
    if clean != place || place.is_empty() {
        return Err("такого місця в архіві бути не може".into());
    }
    let source = PathBuf::from(s(q, "source"));
    if !source.is_file() {
        return Err("Цього файлу вже немає там, звідки його додавали.".into());
    }
    Ok((source, clean))
}

fn on_writer<T: Send + 'static>(
    core: &Core,
    f: impl FnOnce(&Connection) -> Res<T> + Send + 'static,
) -> Res<T> {
    core.writer()
        .submit(Priority::User, move |con| Ok(f(con)))
        .wait()
        .map_err(err)?
}

fn known(con: &Connection, fid: &str) -> Res<bool> {
    Ok(con
        .query_row("SELECT 1 FROM files WHERE id=?", [fid], |_| Ok(()))
        .optional()
        .map_err(err)?
        .is_some())
}

fn origin_job(q: &Value, fid: String) -> impl FnOnce(&Connection) -> Res<()> + Send + 'static {
    let (batch, path, rel) = (
        q["batch"].as_i64().unwrap_or(0),
        s(q, "source").to_string(),
        s(q, "rel").to_string(),
    );
    let (mtime, ctime) = (q["mtime"].as_f64(), q["ctime"].as_f64());
    move |con| import::add_origin(con, &fid, batch, &path, &rel, mtime, ctime).map_err(err)
}

/// Put the file being added at a free place near `want` (`want (2)` if taken): a new file goes in as an
/// import puts it; content the archive already keeps becomes a real copy there. Returns the place.
fn put_here(core: &Core, q: &Value, source: &Path, want: &str) -> Res<String> {
    let con = core.reader()?;
    let (vid, root) = import::volume_path(&con, None).map_err(err)?;
    let fid = import::sha256_file(source).map_err(err)?;
    if known(&con, &fid)? {
        let (root2, want2, fid2) = (root.clone(), want.to_string(), fid.clone());
        let place = on_writer(core, move |con| {
            places::add_copy(con, &fid2, vid, &root2, &want2).map_err(err)
        })?;
        on_writer(core, origin_job(q, fid))?;
        return Ok(place);
    }
    let free = places::free(&con, vid, &root, want).map_err(err)?;
    let meta = std::fs::metadata(source).map_err(err)?;
    let _ = meta;
    import::store(
        core.writer(),
        &con,
        Source::Path(source),
        &Origin {
            name: s(q, "name"),
            origin_path: s(q, "source"),
            rel: s(q, "rel"),
            mtime: q["mtime"].as_f64(),
            ctime: q["ctime"].as_f64(),
            batch_id: q["batch"].as_i64().unwrap_or(0),
            parent_file_id: None,
            volume_id: Some(vid),
            place: Some(&free),
        },
    )
    .map_err(err)?;
    Ok(free)
}

/// Do what he chose for one question. Choices by kind: `name`: skip / replace / both; `same`: skip /
/// both; `elsewhere`: skip / copy / link; `bin`: skip / restore. Returns `{done, place}`.
pub fn answer(core: &Core, q: &Value, choice: &str) -> Res<Value> {
    let kind = s(q, "kind").to_string();
    let allowed: &[&str] = match kind.as_str() {
        "name" => &["skip", "replace", "both"],
        "same" => &["skip", "both"],
        "elsewhere" => &["skip", "copy", "link"],
        "bin" => &["skip", "restore"],
        _ => &[],
    };
    if !allowed.contains(&choice) {
        return Err("такої відповіді на це питання немає".into());
    }
    let (source, place) = checked(q)?;
    let new_id = s(q, "new_id").to_string();
    let (vid, root) = import::volume_path(&core.reader()?, None).map_err(err)?;
    let shown = match (kind.as_str(), choice) {
        ("same" | "elsewhere", "skip") => {
            // the content is kept already: only remember where this copy came from
            on_writer(core, origin_job(q, new_id))?;
            None
        }
        (_, "skip") => None,
        ("name", "replace") => {
            let (root2, place2) = (root.clone(), place.clone());
            on_writer(core, move |con| {
                match places::taken(con, vid, &root2, &place2).map_err(err)? {
                    // the old file goes to the bin, from where it can be put back
                    Some(Taken::Main(id)) => {
                        skrynia_review::actions::trash_how(con, &[id], false, "replace")
                            .map(|_| ())
                            .map_err(err)
                    }
                    Some(Taken::Extra(p)) => {
                        let shown = p.shown().to_string();
                        places::remove(con, vid, &root2, &shown, &mut Moved::new()).map_err(err)
                    }
                    Some(Taken::Stray(disk)) => {
                        let name = place2.rsplit('/').next().unwrap_or(&place2);
                        std::fs::create_dir_all(root2.join(skrynia_import::trash::TRASH))
                            .map_err(err)?;
                        let to = places::free(
                            con,
                            vid,
                            &root2,
                            &format!("{}/{name}", skrynia_import::trash::TRASH),
                        )
                        .map_err(err)?;
                        std::fs::rename(&disk, root2.join(&to)).map_err(err)?;
                        skrynia_import::emptying::remember(con, vid, &root2, &to).map_err(err)
                    }
                    None => Ok(()),
                }
            })?;
            Some(put_here(core, q, &source, &place)?)
        }
        ("name" | "same", "both") => Some(put_here(core, q, &source, &place)?),
        ("elsewhere", "copy" | "link") => {
            let (root2, place2, fid, link) = (
                root.clone(),
                place.clone(),
                new_id.clone(),
                choice == "link",
            );
            let at = on_writer(core, move |con| {
                if link {
                    places::add_link(con, &fid, vid, &root2, &place2).map_err(err)
                } else {
                    places::add_copy(con, &fid, vid, &root2, &place2).map_err(err)
                }
            })?;
            on_writer(core, origin_job(q, new_id))?;
            Some(at)
        }
        ("bin", "restore") => {
            let (root2, place2, fid) = (root.clone(), place.clone(), new_id.clone());
            let at = on_writer(core, move |con| {
                skrynia_review::actions::trash_how(con, std::slice::from_ref(&fid), true, "")
                    .map_err(err)?;
                // out of the bin, and here, where he added it
                let now: Option<String> = con
                    .query_row(
                        "SELECT replace(rel_path,'\\','/') FROM locations WHERE file_id=? AND volume_id=?",
                        params![fid, vid],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(err)?;
                let Some(now) = now else { return Ok(place2) };
                if now.eq_ignore_ascii_case(&place2) {
                    return Ok(now);
                }
                let to = places::free(con, vid, &root2, &place2).map_err(err)?;
                let dst = root2.join(&to);
                if let Some(parent) = dst.parent() {
                    std::fs::create_dir_all(parent).map_err(err)?;
                }
                std::fs::rename(root2.join(&now), &dst).map_err(err)?;
                con.execute(
                    "UPDATE locations SET rel_path=? WHERE file_id=? AND volume_id=?",
                    params![to, fid, vid],
                )
                .map_err(err)?;
                Ok(to)
            })?;
            on_writer(core, origin_job(q, new_id))?;
            Some(at)
        }
        _ => None,
    };
    core.touch();
    Ok(json!({"done": choice, "place": shown}))
}

/// Take a copy or link he made away from a folder; the file itself stays where it lies.
pub fn remove_place(core: &Core, place: &str) -> Res<()> {
    let place = import::place_folder(place).map_err(err)?;
    let (vid, root) = import::volume_path(&core.reader()?, None).map_err(err)?;
    on_writer(core, move |con| {
        places::remove(con, vid, &root, &place, &mut Moved::new()).map_err(err)
    })?;
    core.touch();
    Ok(())
}

/// The files among `files` that have links, so the window can ask before they go to the bin together:
/// each one's id, name and the folders of its links, in words.
pub fn links_of(core: &Core, files: &[String]) -> Res<Value> {
    let con = core.reader()?;
    let mut out = Vec::new();
    for fid in files {
        let links = places::links_of(&con, fid).map_err(err)?;
        if links.is_empty() {
            continue;
        }
        let trashed: bool = con
            .query_row("SELECT trashed_at IS NOT NULL FROM files WHERE id=?", [fid], |r| r.get(0))
            .optional()
            .map_err(err)?
            .unwrap_or(true);
        if trashed {
            continue;
        }
        let name: Option<String> = con
            .query_row(
                "SELECT replace(rel_path,'\\','/') FROM locations WHERE file_id=? LIMIT 1",
                [fid],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        let name = name.unwrap_or_default();
        out.push(json!({
            "id": fid,
            "name": name.rsplit('/').next().unwrap_or(&name),
            "where": folder_words(&name),
            "links": links.iter().map(|p| folder_words(p.shown())).collect::<Vec<_>>(),
        }));
    }
    Ok(json!({ "files": out }))
}
