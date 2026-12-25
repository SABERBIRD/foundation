//! The archive at a glance, search, and one file with all that is known of it. Read only, on a reading
//! connection, so nothing here waits on the writer.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_import::import;
use skrynia_media::playback::{self, Serve};
use skrynia_media::tools::Tools;
use skrynia_store::queue;

use crate::{err, Core, Res};

fn count(con: &Connection, sql: &str) -> i64 {
    con.query_row(sql, [], |r| r.get(0)).unwrap_or(0)
}

/// What is installed in the data folder: a name for each model, or null.
pub fn installed(data: &std::path::Path) -> Value {
    use skrynia_faces::onnx as faces;
    use skrynia_ocr::onnx as ocr;
    use skrynia_speech::{onnx as speech, voices};
    json!({
        "ffmpeg": Tools::locate(data).ffmpeg.is_some(),
        "onnxruntime": ocr::runtime_path(data).is_file(),
        "text": ocr::Models::locate(data).ok().map(|m| m.name),
        "faces": faces::Models::locate(data).ok().map(|m| m.name),
        "speech": speech::Models::locate(data).ok().map(|m| m.name),
        "voices": voices::VoiceModel::locate(data).ok().map(|m| m.name),
    })
}

/// The archive at a glance: files by kind, what waits in each queue, what is installed.
pub fn overview(core: &Core) -> Res<Value> {
    let con = core.reader()?;
    let mut kinds = Map::new();
    let mut st = con
        .prepare("SELECT kind, COUNT(*) FROM files WHERE trashed_at IS NULL GROUP BY kind ORDER BY 2 DESC")
        .map_err(err)?;
    for row in st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map_err(err)?
        .flatten()
    {
        kinds.insert(row.0, row.1.into());
    }
    Ok(json!({
        "data": core.data.display().to_string(),
        "schema": skrynia_store::SCHEMA_VERSION,
        "files": count(&con, "SELECT COUNT(*) FROM files WHERE trashed_at IS NULL"),
        // a file missing from the folder is not in the bin
        "trashed": count(&con, "SELECT COUNT(*) FROM files WHERE trashed_at IS NOT NULL AND json_extract(extra,'$.gone') IS NULL"),
        "kinds": kinds,
        "waiting": waiting(&con),
        "suggestions": count(&con, "SELECT COUNT(*) FROM label_suggestions"),
        "installed": installed(&core.tools()),
    }))
}

/// Tasks waiting in each queue.
pub fn waiting(con: &Connection) -> Value {
    let mut out = Map::new();
    if let Ok(mut st) = con.prepare(
        "SELECT kind, COUNT(*) FROM tasks WHERE state IN ('queued','running') GROUP BY kind",
    ) {
        if let Ok(rows) = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
            for (k, n) in rows.flatten() {
                out.insert(k, n.into());
            }
        }
    }
    Value::Object(out)
}

/// The search words as a full-text query: every word must be there (words are quoted, so nothing in
/// them is taken as query syntax).
fn fts_query(words: &str) -> String {
    words
        .split_whitespace()
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) const HIT: &str =
    "SELECT f.id, (SELECT rel FROM origins o WHERE o.file_id=f.id ORDER BY o.id LIMIT 1),
    f.kind, f.taken_at, f.width, f.height,
    f.sensitive OR EXISTS (SELECT 1 FROM file_labels sl JOIN labels sx ON sx.id=sl.label_id
        WHERE sl.file_id=f.id AND sl.value>0 AND sx.sensitive=1 AND sx.service=0), f.size FROM files f";

/// A few files of an import batch (in the order they were taken), for its thumbnails.
pub(crate) fn batch_sample(con: &Connection, batch: i64, n: usize) -> Vec<Value> {
    let Ok(mut st) = con.prepare(&format!(
        "{HIT} WHERE (f.batch_id=?1 OR f.id IN (SELECT file_id FROM origins WHERE batch_id=?1))
           AND f.trashed_at IS NULL ORDER BY f.taken_at, f.id LIMIT ?2"
    )) else {
        return Vec::new();
    };
    st.query_map(params![batch, n as i64], |r| hit(con, r))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// A picture this small is shown as itself in a grid; a larger one only by its small preview, so a page
/// of results never makes the window decode hundreds of full photos.
const SMALL_PICTURE: i64 = 1_500_000;

/// A picture no larger than its preview would be (480 pixels a side) shows in a grid as the file itself, not as
/// its JPEG preview: the preview would only be the same pixels blurred by JPEG, and the window enlarges the file
/// itself sharply (docs/decisions.md, «Pictures on the screen: small ones stay sharp»). Only kinds the window
/// draws itself.
pub(crate) const PREVIEW_SIDE: i64 = 480;
pub(crate) fn small_itself(
    path: &Option<String>,
    w: Option<i64>,
    h: Option<i64>,
) -> Option<String> {
    let p = path.as_ref()?;
    let (w, h) = (w?, h?);
    if w <= 0 || h <= 0 || w > PREVIEW_SIDE || h > PREVIEW_SIDE {
        return None;
    }
    let ext = Path::new(p).extension()?.to_str()?.to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "png" | "gif" | "bmp" | "webp" | "jpg" | "jpeg" | "ico"
    )
    .then(|| p.clone())
}

/// The small preview made when the file was read (`<store>/кеш/прев'ю/ab/abcd….jpg`, beside the database).
/// While the previews of an older layout move, one not moved yet is found where it was.
pub fn thumb(con: &Connection, fid: &str) -> Option<String> {
    let store = Path::new(con.path()?).parent()?;
    let at = |root: &Path| {
        let p = root
            .join("кеш")
            .join("прев'ю")
            .join(fid.get(..2).unwrap_or(fid))
            .join(format!("{fid}.jpg"));
        p.is_file().then(|| p.display().to_string())
    };
    at(store).or_else(|| {
        let old = crate::place::old_cache_of(store)?;
        // moved between the two looks: it is in its new place now
        at(&old).or_else(|| at(store))
    })
}

/// Where a file of the archive lies on disk.
pub fn on_disk(core: &Core, fid: &str) -> Res<std::path::PathBuf> {
    let con = core.reader()?;
    import::file_path(&con, fid)
        .map_err(err)?
        .ok_or_else(|| "файлу немає на диску".to_string())
}

pub(crate) fn hit(con: &Connection, row: &rusqlite::Row) -> rusqlite::Result<Value> {
    let id: String = row.get(0)?;
    let rel: Option<String> = row.get(1)?;
    let rel = rel.unwrap_or_default();
    let kind: String = row.get(2)?;
    // pictures show as themselves; the path is the file in the archive
    let path = if kind == "image" {
        import::file_path(con, &id)
            .ok()
            .flatten()
            .map(|p| p.display().to_string())
    } else {
        None
    };
    Ok(json!({
        "id": id,
        "name": rel.rsplit(['/', '\\']).next().unwrap_or(&rel),
        "rel": rel,
        "kind": kind,
        "taken_at": row.get::<_, Option<String>>(3)?,
        "width": row.get::<_, Option<i64>>(4)?,
        "height": row.get::<_, Option<i64>>(5)?,
        "sensitive": row.get::<_, i64>(6)? != 0,
        "size": row.get::<_, Option<i64>>(7).ok().flatten(),
        "thumb": if kind == "image" {
            small_itself(&path, row.get(4).ok().flatten(), row.get(5).ok().flatten())
                .or_else(|| thumb(con, &id))
                .or_else(|| {
                let size: Option<i64> = row.get(7).ok().flatten();
                path.clone().filter(|_| size.is_some_and(|s| s <= SMALL_PICTURE))
            })
        } else {
            // a video's frame, when the frames were made
            thumb(con, &id)
        },
        "path": path,
        // a document shows its first lines as a page; a recording shows how long it is
        "lines": if kind == "document" { first_lines(con, &id) } else { None },
        "duration": if kind == "audio" || kind == "video" { duration(con, &id) } else { None },
    }))
}

/// The first few lines of a document's text, for its tile.
fn first_lines(con: &Connection, id: &str) -> Option<String> {
    let t = step(con, id, "text")?;
    let t = t["text"].as_str()?.trim();
    if t.is_empty() {
        return None;
    }
    Some(t.chars().take(320).collect())
}

/// How long a recording is, in seconds: from what the parser read, or from a WAV file's own header.
fn duration(con: &Connection, id: &str) -> Option<f64> {
    let extra: Option<String> = con
        .query_row("SELECT extra FROM files WHERE id=?", [id], |r| r.get(0))
        .ok()
        .flatten();
    if let Some(d) = extra
        .and_then(|e| serde_json::from_str::<Value>(&e).ok())
        .and_then(|e| e.get("duration").and_then(Value::as_f64))
    {
        return Some(d);
    }
    let path = import::file_path(con, id).ok().flatten()?;
    wav_seconds(&path)
}

/// A WAV file's length from its «fmt » and «data» chunks (the first 64 KB are enough).
pub(crate) fn wav_seconds(path: &std::path::Path) -> Option<f64> {
    use std::io::Read;
    let mut buf = vec![0u8; 65536];
    let n = std::fs::File::open(path).ok()?.read(&mut buf).ok()?;
    let b = &buf[..n];
    if n < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return None;
    }
    let (mut pos, mut rate) = (12usize, 0u32);
    while pos + 8 <= n {
        let id = &b[pos..pos + 4];
        let len = u32::from_le_bytes(b[pos + 4..pos + 8].try_into().ok()?);
        if id == b"fmt " && pos + 20 <= n {
            rate = u32::from_le_bytes(b[pos + 16..pos + 20].try_into().ok()?);
        }
        if id == b"data" {
            return (rate > 0).then(|| len as f64 / rate as f64);
        }
        pos += 8 + len as usize + (len as usize & 1);
    }
    None
}

/// Files whose names, text, recognised text or speech have all the words, best first; with no words,
/// the newest files.
pub fn search(core: &Core, words: &str, limit: usize) -> Res<Vec<Value>> {
    let page = search_page(core, words, 0, limit)?;
    Ok(page["hits"].as_array().cloned().unwrap_or_default())
}

/// One page of a search over the whole archive, with how many files match in all (`total`).
///
/// Files that are not read yet have no row in the text index, so a search by words also looks in
/// their names and folders: a large archive whose background work is still going on is searched whole.
pub fn search_page(core: &Core, words: &str, offset: usize, limit: usize) -> Res<Value> {
    let con = core.reader()?;
    let query = fts_query(words);
    if query.is_empty() {
        let total = count(&con, "SELECT COUNT(*) FROM files WHERE trashed_at IS NULL");
        let mut st = con
            .prepare(&format!(
                "{HIT} WHERE f.trashed_at IS NULL ORDER BY {} LIMIT ?1 OFFSET ?2",
                skrynia_slices::filter::Sort::Newest.order_sql()
            ))
            .map_err(err)?;
        let hits = st
            .query_map(params![limit as i64, offset as i64], |r| hit(&con, r))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<Value>>>()
            .map_err(err)?;
        return Ok(json!({"total": total, "offset": offset, "hits": hits}));
    }
    // the files the index knows, best first
    let mut ids: Vec<String> = con
        .prepare(
            "SELECT f.id FROM (SELECT file_id, min(rank) AS r FROM search WHERE search MATCH ?1 GROUP BY file_id) s
             JOIN files f ON f.id=s.file_id WHERE f.trashed_at IS NULL ORDER BY s.r",
        )
        .map_err(err)?
        .query_map([&query], |r| r.get(0))
        .map_err(err)?
        .collect::<rusqlite::Result<_>>()
        .map_err(err)?;
    // then the files not read yet, by their names and folders, newest first
    let wanted: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let mut st = con
        .prepare(
            "SELECT f.id, group_concat(o.rel, ' ') FROM files f LEFT JOIN origins o ON o.file_id=f.id
             WHERE f.trashed_at IS NULL AND f.id NOT IN (SELECT file_id FROM search)
             GROUP BY f.id ORDER BY coalesce(f.taken_at,'') DESC, f.id",
        )
        .map_err(err)?;
    let unread = st
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(err)?;
    for row in unread {
        let (id, rel) = row.map_err(err)?;
        let rel = rel.unwrap_or_default().to_lowercase();
        if wanted.iter().all(|w| rel.contains(w.as_str())) {
            ids.push(id);
        }
    }
    let total = ids.len();
    let mut one = con.prepare(&format!("{HIT} WHERE f.id=?")).map_err(err)?;
    let mut hits = Vec::new();
    for id in ids.iter().skip(offset).take(limit) {
        hits.push(one.query_row([id], |r| hit(&con, r)).map_err(err)?);
    }
    Ok(json!({"total": total, "offset": offset, "hits": hits}))
}

/// A folder of the archive as the user typed it, made safe (`/` between parts, nothing leading out).
pub fn clean_folder(folder: &str) -> Res<String> {
    import::place_folder(folder).map_err(err)
}

/// One folder of the archive as it lies on disk (the originals' folder), for the tree at the left: its
/// folders with how many files are in each (all the way down), and its own files with their names on
/// disk. `dir` is `""` for the top or `a/b` below it. Files in the bin are left out.
pub fn folder(core: &Core, dir: &str) -> Res<Value> {
    let con = core.reader()?;
    let dir = import::place_folder(dir).map_err(err)?;
    let (vid, _) = import::volume_path(&con, None).map_err(err)?;
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let mut st = con
        .prepare(
            "SELECT l.rel_path, f.id FROM locations l JOIN files f ON f.id=l.file_id
             WHERE l.volume_id=?1 AND f.trashed_at IS NULL AND substr(l.rel_path, 1, 1)<>'.'
               AND substr(l.rel_path, 1, length(?2))=?2",
        )
        .map_err(err)?;
    let rows = st
        .query_map(params![vid, prefix], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(err)?;
    let mut folders: std::collections::BTreeMap<String, usize> = Default::default();
    // a few files of each folder, to find a picture for its cover
    let mut inside: std::collections::HashMap<String, Vec<String>> = Default::default();
    let mut own: Vec<(String, String)> = Vec::new();
    for row in rows {
        let (rel, id) = row.map_err(err)?;
        let rest = rel.replace('\\', "/");
        let rest = &rest[prefix.len().min(rest.len())..];
        match rest.split_once('/') {
            Some((sub, _)) => {
                *folders.entry(sub.to_string()).or_default() += 1;
                let some = inside.entry(sub.to_string()).or_default();
                if some.len() < 12 {
                    some.push(id);
                }
            }
            None => own.push((rest.to_string(), id)),
        }
    }
    // files the user put here whose same bytes the archive keeps in another folder: shown here too, so
    // nothing they added is missing from the folder they put it in
    let mut copies: std::collections::HashMap<String, (String, String)> = Default::default();
    for c in import::copy_places(&con, vid).map_err(err)? {
        let Some(rest) = c.place.strip_prefix(prefix.as_str()) else {
            continue;
        };
        match rest.split_once('/') {
            Some((sub, _)) => *folders.entry(sub.to_string()).or_default() += 1,
            None => {
                let (kept, kept_name) = c
                    .kept
                    .rsplit_once('/')
                    .map(|(d, n)| (d.to_string(), n.to_string()))
                    .unwrap_or_else(|| (String::new(), c.kept.clone()));
                copies.insert(rest.to_string(), (kept, kept_name));
                own.push((rest.to_string(), c.file_id));
            }
        }
    }
    // copies and links he made (docs/decisions.md, «The same file twice»): shown in their folders as the
    // file itself; every place of a linked file carries the same mark, the real one too
    let mut made: std::collections::HashMap<String, String> = Default::default();
    let mut linked: std::collections::HashSet<String> = Default::default();
    for p in skrynia_import::places::of_volume(&con, vid).map_err(err)? {
        if p.kind == "link" {
            let trashed: bool = con
                .query_row(
                    "SELECT trashed_at IS NOT NULL FROM files WHERE id=?",
                    [&p.file_id],
                    |r| r.get(0),
                )
                .unwrap_or(true);
            if trashed {
                continue;
            }
            linked.insert(p.file_id.clone());
        }
        let shown = p.shown().to_string();
        let Some(rest) = shown.strip_prefix(prefix.as_str()) else {
            continue;
        };
        match rest.split_once('/') {
            Some((sub, _)) => *folders.entry(sub.to_string()).or_default() += 1,
            None => {
                made.insert(rest.to_string(), p.kind.clone());
                own.push((rest.to_string(), p.file_id));
            }
        }
    }
    own.sort_by_key(|(name, _)| name.to_lowercase());
    let mut one = con.prepare(&format!("{HIT} WHERE f.id=?")).map_err(err)?;
    let mut files = Vec::new();
    for (name, id) in own {
        let mut h = one.query_row([&id], |r| hit(&con, r)).map_err(err)?;
        if let Some((kept, kept_name)) = copies.get(&name) {
            h["copy_of"] = json!(kept);
            h["copy_name"] = json!(kept_name);
            h["copy_here"] = json!(*kept == prefix.trim_end_matches('/'));
        }
        if let Some(kind) = made.get(&name) {
            h["place_kind"] = json!(kind);
            h["place"] = json!(format!("{prefix}{name}"));
            let kept: Option<String> = con
                .query_row(
                    "SELECT replace(rel_path,'\\','/') FROM locations WHERE file_id=? LIMIT 1",
                    [&id],
                    |r| r.get(0),
                )
                .ok();
            h["kept"] = json!(kept.map(|k| crate::conflicts::folder_words(&k)));
        }
        if linked.contains(&id) {
            h["linked"] = json!(true);
        }
        h["disk_name"] = json!(name);
        files.push(h);
    }
    let mut folders: Vec<(String, usize)> = folders.into_iter().collect();
    folders.sort_by_key(|(name, _)| name.to_lowercase());
    Ok(json!({
        "dir": dir,
        "folders": folders
            .into_iter()
            .map(|(name, files)| {
                // the cover: the first of its files that has a picture
                let cover = inside
                    .get(&name)
                    .and_then(|ids| ids.iter().find_map(|id| thumb(&con, id)));
                json!({"name": name, "path": format!("{prefix}{name}"), "files": files, "cover": cover})
            })
            .collect::<Vec<_>>(),
        "files": files,
    }))
}

fn step(con: &Connection, fid: &str, step: &str) -> Option<Value> {
    queue::get_result(con, fid, step).ok().flatten()
}

/// One file with all that is known of it: where it came from, its date, labels, how to show or play it,
/// its text, the text on its pictures, what is said in it, its faces.
pub fn file(core: &Core, fid: &str) -> Res<Value> {
    let con = core.reader()?;
    type Row = (
        String,
        String,
        i64,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<i64>,
        i64,
    );
    let row: Option<Row> = con
        .query_row(
            "SELECT kind, ext, size, taken_at, date_source, width, height,
             sensitive OR EXISTS (SELECT 1 FROM file_labels sl JOIN labels sx ON sx.id=sl.label_id
                 WHERE sl.file_id=files.id AND sl.value>0 AND sx.sensitive=1 AND sx.service=0)
             FROM files WHERE id=?",
            [fid],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()
        .map_err(err)?;
    let Some((kind, ext, size, taken_at, date_source, width, height, sensitive)) = row else {
        return Err("такого файла в архіві немає".into());
    };
    let origins = import::origins_of(&con, fid).map_err(err)?;
    let path = import::file_path(&con, fid)
        .map_err(err)?
        .map(|p| p.display().to_string());
    // where the file lies in the archive (its folder, by name) and when it was last changed on disk
    let place: Option<String> = import::volume_path(&con, None)
        .ok()
        .and_then(|(vid, _)| {
            con.query_row(
                "SELECT rel_path FROM locations WHERE volume_id=?1 AND file_id=?2 ORDER BY rel_path LIMIT 1",
                params![vid, fid],
                |r| r.get::<_, String>(0),
            )
            .ok()
        })
        .map(|rel| {
            let rel = rel.replace('\\', "/");
            rel.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default()
        });
    let modified = path
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    let mut serve = playback::serve(&con, &core.store, fid).map_err(err)?;
    if serve == Serve::Waiting {
        // a copy of an older layout that has not moved yet
        if let Some(old) = crate::place::old_cache_of(&core.store) {
            serve = playback::serve(&con, &old, fid).map_err(err)?;
        }
    }
    let play = match serve {
        Serve::Play { path, mime } => json!({"path": path.display().to_string(), "mime": mime}),
        // a copy is needed and nothing can make one until «Відео й звук» is installed: say so, never wait
        Serve::Waiting
            if skrynia_media::tools::Tools::locate(&core.tools())
                .ffmpeg_command()
                .is_none() =>
        {
            json!({"failed": "потрібне «Відео й звук»", "needs": "video"})
        }
        Serve::Waiting => json!({"waiting": true}),
        Serve::Failed(why) => json!({"failed": why}),
        Serve::NotVideo => Value::Null,
    };
    let mut labels = Vec::new();
    let mut st = con
        .prepare(
            "SELECT DISTINCT d.name FROM applied_statements s JOIN label_details d ON d.id=s.label_id
             JOIN labels l ON l.id=s.label_id
             WHERE s.file_id=? AND s.sign>0 AND l.service=0 ORDER BY d.name",
        )
        .map_err(err)?;
    for r in st
        .query_map([fid], |r| r.get::<_, String>(0))
        .map_err(err)?
        .flatten()
    {
        // labels have no types: only the name is shown
        labels.push(json!({"name": r}));
    }
    let text = step(&con, fid, "text").and_then(|t| t["text"].as_str().map(str::to_string));
    let ocr = step(&con, fid, "ocr").map(|o| o["text"].clone());
    // what the photo shows, as the model described it (the Python archive kept only `description`)
    let described =
        step(&con, fid, "describe").and_then(|d| d["description"].as_str().map(str::to_string));
    let speech = step(&con, fid, skrynia_speech::job::KIND);
    let faces = step(&con, fid, skrynia_faces::job::KIND)
        .map(|f| f["faces"].clone())
        .unwrap_or(Value::Null);
    // the user said this file is not a duplicate of some other («Знову шукати дублі» takes it back)
    let apart = skrynia_import::dups::is_apart(&con, fid).map_err(err)?;
    Ok(json!({
        "id": fid,
        "apart": apart,
        "name": origins.first().map(|r| r.rsplit(['/', '\\']).next().unwrap_or(r).to_string()),
        "origins": origins,
        "kind": kind,
        "ext": ext,
        "size": size,
        "taken_at": taken_at,
        "date_source": date_source,
        "place": place,
        "modified": modified,
        "width": width,
        "height": height,
        "sensitive": sensitive != 0,
        "path": path,
        "play": play,
        "labels": labels,
        "text": text,
        "ocr": ocr,
        "description": described,
        "speech": speech,
        "faces": faces,
    }))
}

/// The user opened a video whose copy is not made yet: it goes to the front of the queue.
pub fn hurry_playback(core: &Core, fid: &str) {
    // not waited on: the window goes on, the copy comes when the background work gets to it
    let _ = playback::hurry(core.writer(), fid);
}

#[cfg(test)]
mod wav_tests {
    #[test]
    fn a_wav_header_gives_its_length() {
        // 16 kHz mono 16-bit: byte rate 32000; 64000 bytes of data = 2 s
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36u32 + 64000).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&16000u32.to_le_bytes());
        b.extend_from_slice(&32000u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&64000u32.to_le_bytes());
        b.resize(b.len() + 64000, 0);
        let dir = std::env::temp_dir().join(format!("skrynia-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.wav");
        std::fs::write(&p, &b).unwrap();
        assert_eq!(super::wav_seconds(&p), Some(2.0));
        std::fs::write(&p, b"not a wav").unwrap();
        assert_eq!(super::wav_seconds(&p), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}

#[cfg(test)]
mod small_pictures {
    use super::small_itself;

    #[test]
    fn a_small_picture_shows_as_itself_not_its_jpeg_preview() {
        let p = Some("/a/sprite.PNG".to_string());
        assert_eq!(small_itself(&p, Some(32), Some(32)), p);
        assert_eq!(small_itself(&p, Some(480), Some(200)), p);
        // larger than a preview, or of unknown size: the preview as before
        assert_eq!(small_itself(&p, Some(481), Some(10)), None);
        assert_eq!(small_itself(&p, None, Some(10)), None);
        // a kind the window does not draw itself
        assert_eq!(
            small_itself(&Some("/a/x.heic".into()), Some(32), Some(32)),
            None
        );
        assert_eq!(small_itself(&None, Some(32), Some(32)), None);
    }
}
