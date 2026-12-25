//! `process.parse_file` and the parse queue: everything a file itself tells, put on it as signal labels.
//!
//! No conclusions and no models: dates, the name's pattern, folders, the kind, the camera, GPS, the
//! colours, the text and metadata of documents, identifiers in the text. Files no reader opens still get
//! the signals of their name, path and file times, and the service label «Вміст не розібрано».
//!
//! The work is split so that the writer is never held up by reading files: [`parse_file`] reads the
//! database with a read connection, reads and decodes the file on the calling thread, stores e-mail
//! attachments through the importer, and only then hands one short job to the writer that puts every
//! change in, in the same order as Python. If the user changed the file's data in between, the work is
//! done again, so the user's change is never overwritten.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::NaiveDateTime;
use indexmap::IndexMap;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use skrynia_import::{dates, import, names, pytime, Origin, Source};
use skrynia_labels::{SENSITIVE, UNPARSED};
use skrynia_store::labels::{self as db, Assign, Scope};
use skrynia_store::queue::{enqueue, save_result, ResultMeta};
use skrynia_store::{dumps, now, Priority, Result, Writer};

use crate::{decode, entities, image, readers, text};

/// `process.KIND_UA`.
pub fn kind_ua(kind: &str) -> &'static str {
    match kind {
        "image" => "фото",
        "document" => "документ",
        "video" => "відео",
        "audio" => "аудіо",
        "archive" => "архів",
        _ => "інше",
    }
}

/// `process.DATE_RELIABILITY`: how far a source of the date can be trusted.
pub fn date_reliability(source: &str) -> f64 {
    match source {
        "user" | "exif" => 1.0,
        "video" | "email" => 0.9,
        "filename" => 0.8,
        "document" => 0.7,
        "mtime" => 0.4,
        _ => 0.1,
    }
}

/// `process.DATE_PRIORITY`.
pub const DATE_PRIORITY: [&str; 8] = [
    "user", "exif", "video", "email", "filename", "document", "mtime", "import",
];

/// `images.READABLE`.
pub const IMAGE_READABLE: [&str; 6] = ["jpeg", "png", "gif", "bmp", "tiff", "webp"];
/// Documents whose pictures are read for text (scanned PDF pages, pictures in Office and OpenDocument
/// files); their own text layer is read by the readers here.
pub const DOCUMENT_OCR: [&str; 7] = ["pdf", "docx", "xlsx", "pptx", "odt", "ods", "odp"];
/// Text recognition waits behind reading (10) and before playback copies.
pub const OCR_PRIORITY: i64 = 40;
/// Priority of finding faces (`skrynia-faces`): after the text on pictures.
pub const FACES_PRIORITY: i64 = 45;
/// The same number as `skrynia_media::playback::PRIORITY`.
pub const PLAYBACK_PRIORITY: i64 = 60;

/// Speech to text (`skrynia-speech`): after faces, before playback copies.
pub const SPEECH_PRIORITY: i64 = 50;
/// Voice notes and other recordings (kind `audio`) are read before everything else: they are short, and
/// the user is often waiting for their text (his words: «нафіга користувачу чекати, поки пройде там ціле
/// відео, якщо воно може швиденько розібратися з нотаткою»). Smaller is sooner, so even the reading of
/// new files (10/20) comes after them.
pub const VOICE_PRIORITY: i64 = 5;

/// The speech queue's priority of a file of this kind: voice notes first, videos in their turn.
pub fn speech_priority(kind: &str) -> i64 {
    if kind == "audio" {
        VOICE_PRIORITY
    } else {
        SPEECH_PRIORITY
    }
}
/// Extensions read for speech besides what is sniffed as audio or video (sounds with no clear signature).
pub const SPEECH_EXT: [&str; 6] = [".mp3", ".aac", ".amr", ".wma", ".opus", ".m4a"];

/// The text of the newest good result of one recognition step (`ocr`, `speech`, `describe`) of a file.
pub fn step_text(con: &Connection, fid: &str, step: &str) -> Result<Option<String>> {
    let data: Option<String> = con
        .query_row(
            "SELECT data FROM results WHERE file_id=? AND step=? AND status='ok'
             ORDER BY created_at DESC LIMIT 1",
            params![fid, step],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match data {
        // a description the Python archive wrote has no `text`, only its `description`
        Some(d) => {
            let v = serde_json::from_str::<Value>(&d)?;
            v["text"]
                .as_str()
                .or_else(|| v["description"].as_str())
                .filter(|t| !t.trim().is_empty())
                .map(str::to_string)
        }
        None => None,
    })
}

/// The text of the newest good text-recognition result of a file.
pub fn ocr_text(con: &Connection, fid: &str) -> Result<Option<String>> {
    step_text(con, fid, "ocr")
}

/// Everything recognised in a file, searched with its own text: the text on its pictures, then what is
/// said in it, then what the photo shows (its description).
pub fn recognised_text(con: &Connection, fid: &str) -> Result<Option<String>> {
    let parts: Vec<String> = [
        step_text(con, fid, "ocr")?,
        step_text(con, fid, "speech")?,
        step_text(con, fid, "describe")?,
    ]
    .into_iter()
    .flatten()
    .collect();
    Ok((!parts.is_empty()).then(|| parts.join("\n\n")))
}

/// After a recognition result was saved: the file's row in search gets the new recognised text in place
/// of `old` (what [`recognised_text`] gave before the save), and the secrets check runs again on all of
/// it. The user's own decision about «Чутливе» is never changed. A file not read yet gets this when it is.
pub fn update_recognised(con: &Connection, fid: &str, old: Option<&str>) -> Result<()> {
    let row: Option<(String, String, String)> = con
        .query_row(
            "SELECT name, path, body FROM search WHERE file_id=?",
            [fid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((name, path, body)) = row else {
        return Ok(());
    };
    let base = match old {
        Some(o) if body == o => "",
        Some(o) => body
            .strip_suffix(o)
            .and_then(|b| b.strip_suffix("\n\n"))
            .unwrap_or(&body),
        None => &body,
    };
    let new = recognised_text(con, fid)?.unwrap_or_default();
    let body = with_ocr(base, &new);
    index_search(con, fid, &name, &path, &body)?;
    let extra: Option<String> =
        con.query_row("SELECT extra FROM files WHERE id=?", [fid], |r| r.get(0))?;
    let extra: Map<String, Value> = extra
        .and_then(|e| serde_json::from_str(&e).ok())
        .unwrap_or_default();
    let secrets = if body.is_empty() {
        entities::Secrets::default()
    } else {
        entities::scan_secrets(&body)
    };
    apply_sensitive(con, fid, &secrets, sensitive_user(&extra))
}

/// A file's searchable text with the text recognised on its picture after it.
pub fn with_ocr(body: &str, ocr: &str) -> String {
    match (body.is_empty(), ocr.trim().is_empty()) {
        (_, true) => body.to_string(),
        (true, false) => ocr.to_string(),
        (false, false) => format!("{body}\n\n{ocr}"),
    }
}

/// Where parsing puts what it makes, and what else is installed.
#[derive(Debug, Clone)]
pub struct Options {
    /// The folder of previews (Python `cfg.previews`): `<data>/кеш/прев'ю`.
    pub previews: PathBuf,
    /// Queue each picture for CLIP, as Python does once the CLIP model is installed.
    pub enqueue_clip: bool,
    /// Queue each video for its playback check and copy (`skrynia-media`). The Python app has no such
    /// job, so this is off in [`Options::for_archive`]; the Rust app turns it on.
    pub enqueue_playback: bool,
    /// Queue each picture for text recognition (`skrynia-ocr`), once its model is installed.
    pub enqueue_ocr: bool,
    /// Queue each picture for finding faces (`skrynia-faces`), once its models are installed. Off for the
    /// Python app, which has no such job.
    pub enqueue_faces: bool,
    /// Also queue videos for text recognition and faces (their frames are taken by ffmpeg), when those
    /// are on. Off for the Python app.
    pub video_frames: bool,
    /// Queue sound and videos for speech to text (`skrynia-speech`), once its model and ffmpeg are
    /// installed. Off for the Python app, which has no such job.
    pub enqueue_speech: bool,
}

impl Options {
    /// The options for an archive file `<data>/skrynia.sqlite`.
    pub fn for_archive(archive: &Path) -> Self {
        let data = archive.parent().unwrap_or(Path::new("."));
        Self {
            previews: data.join("кеш").join("прев'ю"),
            enqueue_clip: false,
            enqueue_playback: false,
            enqueue_ocr: false,
            enqueue_faces: false,
            video_frames: false,
            enqueue_speech: false,
        }
    }

    /// `process.preview_path`.
    pub fn preview_path(&self, fid: &str) -> PathBuf {
        self.previews
            .join(fid.get(..2).unwrap_or(fid))
            .join(format!("{fid}.jpg"))
    }
}

/// Python's `datetime.isoformat()` of a naive time.
pub fn py_iso(d: &NaiveDateTime) -> String {
    if d.and_utc().timestamp_subsec_nanos() == 0 {
        d.format("%Y-%m-%dT%H:%M:%S").to_string()
    } else {
        d.format("%Y-%m-%dT%H:%M:%S%.6f").to_string()
    }
}

/// `datetime.fromisoformat` for the naive times the archive keeps.
pub fn py_fromiso(s: &str) -> Option<NaiveDateTime> {
    text::from_isoformat(s).map(|(d, _)| d)
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// One signal: `sig(facet, value, conf, val)`.
#[derive(Debug, Clone)]
struct Sig {
    facet: &'static str,
    value: String,
    conf: f64,
    val: Option<Value>,
}

/// The writes of one parse, in Python's order.
#[derive(Debug, Clone)]
enum Step {
    Sig(Sig),
    Project {
        root: String,
        name: String,
    },
    ImageRow {
        width: usize,
        height: usize,
        pixel_hash: String,
        dhash: String,
    },
    Result {
        step: &'static str,
        model: &'static str,
        data: Value,
        version: i64,
    },
    EnqueueClip,
    Enqueue(&'static str, i64),
    ScanLabel,
    Letter {
        name: String,
        attachment: String,
    },
}

fn sig(
    steps: &mut Vec<Step>,
    facet: &'static str,
    value: Option<&str>,
    conf: f64,
    val: Option<Value>,
) {
    if let Some(value) = value.filter(|v| !v.is_empty()) {
        steps.push(Step::Sig(Sig {
            facet,
            value: value.to_string(),
            conf,
            val,
        }));
    }
}

struct FileRow {
    kind: String,
    sniffed: String,
    ext: String,
    extra_text: Option<String>,
    added_at: String,
}

struct OriginRow {
    rel: String,
    batch_id: Option<i64>,
    mtime: Option<String>,
}

/// Everything read from the database before the file is opened.
struct Facts {
    file: FileRow,
    path: Option<PathBuf>,
    origins: Vec<OriginRow>,
    projects: IndexMap<String, String>,
    unreliable: Vec<String>,
    /// The text recognised in the file (`skrynia-ocr`, `skrynia-speech`), when there is some.
    ocr: Option<String>,
}

fn batch_stats(con: &Connection, origins: &[OriginRow]) -> Result<Vec<Map<String, Value>>> {
    let mut ids: Vec<i64> = origins
        .iter()
        .filter_map(|o| o.batch_id)
        .filter(|b| *b != 0)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let mut out = Vec::new();
    for b in ids {
        let s: Option<String> = con
            .query_row("SELECT stats FROM batches WHERE id=?", [b], |r| r.get(0))
            .optional()?;
        if let Some(Value::Object(m)) = s.map(|s| serde_json::from_str(&s)).transpose()? {
            out.push(m);
        }
    }
    Ok(out)
}

/// The folders he said are no projects (meta `not_projects`, written by `skrynia-review`).
fn not_projects(con: &Connection) -> Result<Vec<String>> {
    let raw: Option<String> = con
        .query_row("SELECT value FROM meta WHERE key='not_projects'", [], |r| r.get(0))
        .optional()?;
    Ok(raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default())
}

fn facts(con: &Connection, fid: &str) -> Result<Facts> {
    let file = con.query_row(
        "SELECT kind, sniffed, ext, extra, added_at FROM files WHERE id=?",
        [fid],
        |r| {
            Ok(FileRow {
                kind: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                sniffed: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ext: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                extra_text: r.get(3)?,
                added_at: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            })
        },
    )?;
    let mut st =
        con.prepare("SELECT rel, batch_id, mtime FROM origins WHERE file_id=? ORDER BY id")?;
    let origins = st
        .query_map([fid], |r| {
            Ok(OriginRow {
                rel: r.get(0)?,
                batch_id: r.get(1)?,
                mtime: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut projects = IndexMap::new();
    let mut unreliable = Vec::new();
    for stats in batch_stats(con, &origins)? {
        if let Some(Value::Object(p)) = stats.get("projects") {
            for (root, name) in p {
                projects.insert(root.clone(), name.as_str().unwrap_or_default().to_string());
            }
        }
        if let Some(Value::Array(u)) = stats.get("mtime_unreliable") {
            unreliable.extend(u.iter().filter_map(|v| v.as_str().map(str::to_string)));
        }
    }
    // his «Це просто папка» comes before what the import took for a project
    for root in not_projects(con)? {
        projects.shift_remove(&root);
    }
    Ok(Facts {
        file,
        path: import::file_path(con, fid)?,
        origins,
        projects,
        unreliable,
        ocr: recognised_text(con, fid)?,
    })
}

/// What a parse found, ready to be written.
struct Plan {
    extra_text: Option<String>,
    steps: Vec<Step>,
    date_sig: Option<Sig>,
    dates_doubt: Option<String>,
    secrets: entities::Secrets,
    sensitive_user: Option<bool>,
    state: &'static str,
    flags: Vec<String>,
    extra: Map<String, Value>,
    taken: NaiveDateTime,
    date_source: &'static str,
    reader: Option<(&'static str, i64)>,
    search: (String, String, String),
}

fn stem_of(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

fn folder_of(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(f, _)| f)
}

fn image_branch(
    data: &[u8],
    fid: &str,
    opt: &Options,
    steps: &mut Vec<Step>,
    extra: &mut Map<String, Value>,
    cands: &mut Vec<(NaiveDateTime, &'static str, bool)>,
) -> std::result::Result<(), String> {
    let p = decode::open(data).map_err(|e| e.to_string())?;
    let a = image::analyze(&p);
    let e = &a.exif;
    // the stored result is Python's info dict without the palette, keys in its order
    let mut info = Map::new();
    info.insert("format".into(), json!(a.format));
    info.insert("width".into(), json!(a.width));
    info.insert("height".into(), json!(a.height));
    info.insert("frames".into(), json!(a.frames));
    if let Some(t) = e.taken {
        info.insert("taken".into(), json!(py_iso(&t)));
    }
    if let Some(t) = e.taken_tag {
        info.insert("taken_tag".into(), json!(t));
    }
    if let Some(s) = &e.subsec {
        info.insert("subsec".into(), json!(s));
    }
    if let Some(c) = &e.camera {
        info.insert("camera".into(), json!(c));
    }
    if let Some(s) = &e.software {
        info.insert("software".into(), json!(s));
    }
    if let Some((la, lo)) = e.gps {
        info.insert("gps".into(), json!([la, lo]));
    }
    if let Some(t) = e.tags {
        info.insert("tags".into(), json!(t));
    }
    info.insert("pixel_hash".into(), json!(a.pixel_hash));
    info.insert("dhash".into(), json!(a.dhash));
    let q = &a.quality;
    let quality = json!({"sharp": q.sharp, "clipped": q.clipped, "brightness": q.brightness, "contrast": q.contrast});
    info.insert("quality".into(), quality.clone());

    steps.push(Step::ImageRow {
        width: a.width,
        height: a.height,
        pixel_hash: a.pixel_hash.clone(),
        dhash: a.dhash.clone(),
    });
    steps.push(Step::Result {
        step: "image",
        model: "pillow",
        data: Value::Object(info),
        version: image::VERSION,
    });
    for (k, v) in [
        ("camera", e.camera.clone().map(Value::String)),
        ("subsec", e.subsec.clone().map(Value::String)),
    ] {
        if let Some(v) = v.filter(|v| truthy(Some(v))) {
            extra.insert(k.into(), v);
        }
    }
    extra.insert("quality".into(), quality);
    if !e.shot.is_empty() {
        let shot: Map<String, Value> = e
            .shot
            .iter()
            .map(|(k, v)| {
                let v = match v {
                    crate::exif::ShotValue::Number(x) => json!(x),
                    crate::exif::ShotValue::Name(s) => json!(s),
                };
                ((*k).to_string(), v)
            })
            .collect();
        extra.insert("shot".into(), Value::Object(shot));
    }
    if let Some(t) = e.taken {
        cands.push((t, "exif", true));
    }
    sig(steps, "Камера", e.camera.as_deref(), 1.0, None);
    sig(steps, "Програма", e.software.as_deref(), 0.5, None);
    if let Some((la, lo)) = e.gps {
        extra.insert("gps".into(), json!([la, lo]));
        sig(
            steps,
            "Місце (GPS)",
            Some(&format!("≈ {la:.1}, {lo:.1}")),
            0.7,
            Some(json!({"lat": la, "lon": lo})),
        );
    }
    for c in &a.palette {
        if c.role == "акцент" {
            let conf = image::py_round((0.3 + c.share * 3.0).min(0.6), 2);
            sig(
                steps,
                "Колір",
                Some(c.name),
                conf,
                Some(json!({"роль": "акцент", "частка": c.share})),
            );
        } else {
            sig(
                steps,
                "Колір",
                Some(c.name),
                c.share,
                Some(json!({"роль": "основний", "частка": c.share})),
            );
        }
    }
    let (w, h) = (a.width as f64, a.height as f64);
    let shape = if (w - h).abs() < 0.05 * w.max(h) {
        "квадрат"
    } else if w > h {
        "горизонтальне"
    } else {
        "вертикальне"
    };
    sig(steps, "Орієнтація", Some(shape), 0.3, None);
    if a.frames > 1 {
        sig(steps, "Анімація", Some("так"), 0.5, None);
    }
    write_preview(&p, &opt.preview_path(fid));
    if opt.enqueue_clip {
        steps.push(Step::EnqueueClip);
    }
    if opt.enqueue_ocr {
        steps.push(Step::Enqueue("ocr", OCR_PRIORITY));
    }
    if opt.enqueue_faces {
        steps.push(Step::Enqueue("faces", FACES_PRIORITY));
    }
    Ok(())
}

/// `images.make_preview`: a failed preview is not an error of the parse.
fn write_preview(p: &decode::Picture, out: &Path) -> bool {
    let Some(jpeg) = image::preview(p, 480) else {
        return false;
    };
    let Some(dir) = out.parent() else {
        return false;
    };
    let tmp = out.with_extension("tmp");
    std::fs::create_dir_all(dir).is_ok()
        && std::fs::write(&tmp, jpeg).is_ok()
        && std::fs::rename(&tmp, out).is_ok()
}

fn lang_name(code: &str) -> Option<&'static str> {
    Some(match code {
        "uk" => "українська",
        "ru" => "російська",
        "en" => "англійська",
        "cyr" => "кирилиця",
        _ => return None,
    })
}

fn capitalise(kind: &str) -> String {
    let mut c = kind.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// Read the file and work out every write; e-mail attachments are stored on the way.
fn plan(writer: &Writer, reader: &Connection, opt: &Options, fid: &str, f: &Facts) -> Result<Plan> {
    let row = &f.file;
    let mut extra: Map<String, Value> = match row.extra_text.as_deref().filter(|s| !s.is_empty()) {
        Some(s) => serde_json::from_str(s)?,
        None => Map::new(),
    };
    let mut steps = Vec::new();

    let proj = f.origins.iter().find_map(|o| {
        f.projects
            .iter()
            .find(|(root, _)| o.rel.starts_with(&format!("{root}/")))
            .map(|(r, n)| (r.clone(), n.clone()))
    });
    if let Some((root, name)) = proj {
        extra.insert("project".into(), json!(root));
        steps.push(Step::Project { root, name });
    } else {
        extra.shift_remove("project");
    }

    sig(&mut steps, "Тип", Some(kind_ua(&row.kind)), 1.0, None);
    let format = if row.sniffed != "unknown" {
        row.sniffed.clone()
    } else {
        Some(row.ext.trim_start_matches('.'))
            .filter(|e| !e.is_empty())
            .unwrap_or("без розширення")
            .to_string()
    };
    sig(&mut steps, "Формат", Some(&format), 1.0, None);

    let mut cands: Vec<(NaiveDateTime, &'static str, bool)> = Vec::new();
    let (mut search_names, mut search_paths) = (Vec::new(), Vec::new());
    for o in &f.origins {
        let name = o.rel.rsplit('/').next().unwrap_or("");
        let stem = stem_of(name);
        search_names.push(format!("{name} {}", names::words(stem).join(" ")));
        let folder = folder_of(&o.rel);
        search_paths.push(format!(
            "{} {}",
            folder.replace('/', " / "),
            names::words(folder).join(" ")
        ));
        for part in folder.split('/').filter(|p| !p.is_empty()) {
            sig(
                &mut steps,
                "Папка",
                Some(part),
                if names::is_generic_folder(part) {
                    0.2
                } else {
                    0.6
                },
                None,
            );
        }
        if let Some(d) = names::parse_filename_date(stem) {
            cands.push((d.date, "filename", d.has_time));
        }
        if let Some((pattern, n)) = names::series(stem) {
            sig(
                &mut steps,
                "Серія назви",
                Some(&pattern),
                0.5,
                Some(json!({"n": n, "folder": folder})),
            );
        }
        if let Some(mt) = o.mtime.as_deref().filter(|m| !m.is_empty()) {
            if !f.unreliable.iter().any(|u| u == folder) {
                if let Some(d) = py_fromiso(mt) {
                    cands.push((d, "mtime", true));
                }
            }
        }
    }

    let mut body = String::new();
    let mut reader_used: Option<(&'static str, i64)> = None;
    let mut state = "ok";
    let mut flags: Vec<String> = Vec::new();
    let read_file = || -> std::result::Result<Vec<u8>, String> {
        let path = f
            .path
            .as_ref()
            .ok_or_else(|| "файла немає в архіві".to_string())?;
        std::fs::read(path).map_err(|e| e.to_string())
    };

    if row.kind == "image" && IMAGE_READABLE.contains(&row.sniffed.as_str()) {
        let outcome = read_file()
            .and_then(|data| image_branch(&data, fid, opt, &mut steps, &mut extra, &mut cands));
        match outcome {
            Ok(()) => reader_used = Some(("pillow", image::VERSION)),
            Err(e) => {
                state = "error";
                flags.push(format!("помилка читання зображення: {e}"));
            }
        }
    } else if row.kind == "video" && ["mp4", "mov", "3gp"].contains(&row.sniffed.as_str()) {
        let vm = f.path.as_deref().map(dates::mp4_meta).unwrap_or_default();
        reader_used = Some(("mp4-atoms", 1));
        let mut data = Map::new();
        if let Some(c) = vm.created {
            cands.push((c, "video", true));
            data.insert("created".into(), json!(py_iso(&c)));
        }
        if let Some(d) = vm.duration {
            extra.insert("duration".into(), json!(d));
            data.insert("duration".into(), json!(d));
        }
        steps.push(Step::Result {
            step: "meta",
            model: "mp4-atoms",
            data: Value::Object(data),
            version: 1,
        });
        state = "no_reader";
    } else if let Some((rname, rver)) = readers::reader_for(&row.sniffed) {
        match read_file().and_then(|data| readers::read(&row.sniffed, data)) {
            Ok(res) => {
                reader_used = Some((rname, i64::from(rver)));
                body = res.text;
                let meta = text::clean_meta(&res.meta);
                flags.extend(res.flags);
                steps.push(Step::Result {
                    step: "text",
                    model: rname,
                    data: json!({"text": body, "meta": meta, "flags": flags}),
                    version: i64::from(rver),
                });
                let get = |k: &str| {
                    meta.get(k)
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                };
                if let Some(d) = get("created").and_then(py_fromiso) {
                    cands.push((
                        d,
                        if row.sniffed == "eml" {
                            "email"
                        } else {
                            "document"
                        },
                        true,
                    ));
                }
                sig(&mut steps, "Автор", get("author"), 0.6, None);
                sig(
                    &mut steps,
                    "Програма",
                    get("app").or_else(|| get("producer")),
                    0.4,
                    None,
                );
                sig(&mut steps, "Від кого", get("from"), 0.8, None);
                sig(
                    &mut steps,
                    "Мова",
                    text::detect_lang(&body).and_then(lang_name),
                    0.6,
                    None,
                );
                if let Some(p) = meta.get("pages").filter(|p| truthy(Some(p))) {
                    extra.insert("pages".into(), p.clone());
                }
                if let Some(t) = get("title") {
                    extra.insert("title".into(), json!(text::head(t, 300)));
                }
                let ents = if entities::CODE_EXT.contains(&row.ext.as_str()) {
                    Vec::new()
                } else {
                    entities::extract(&body, 30)
                };
                if !ents.is_empty() {
                    let data: Map<String, Value> = ents
                        .iter()
                        .map(|(k, v)| (k.to_string(), json!(v)))
                        .collect();
                    steps.push(Step::Result {
                        step: "entities",
                        model: "regex",
                        data: Value::Object(data),
                        version: 1,
                    });
                }
                for kind in entities::LABEL_KINDS {
                    for v in ents.iter().filter(|(k, _)| *k == kind).flat_map(|(_, v)| v) {
                        let facet: &'static str = match kind {
                            "телефон" => "Телефон",
                            "email" => "Email",
                            "номер авто" => "Номер авто",
                            "номер" => "Номер",
                            other => other,
                        };
                        debug_assert_eq!(facet, capitalise(kind));
                        sig(&mut steps, facet, Some(v), 0.9, None);
                    }
                }
                if flags.iter().any(|f| f == "скан без тексту") {
                    steps.push(Step::ScanLabel);
                }
                if !res.attachments.is_empty() {
                    if let Err(e) = store_attachments(
                        writer,
                        reader,
                        fid,
                        &f.origins,
                        &meta,
                        &res.attachments,
                        &mut steps,
                    ) {
                        state = "error";
                        flags.push(format!("помилка читача {rname}: {e}"));
                    }
                }
            }
            Err(e) => {
                state = "error";
                flags.push(format!("помилка читача {rname}: {e}"));
            }
        }
    } else {
        state = "no_reader";
    }
    if row.kind == "video" && opt.enqueue_playback {
        steps.push(Step::Enqueue("playback", PLAYBACK_PRIORITY));
    }
    if opt.enqueue_ocr && DOCUMENT_OCR.contains(&row.sniffed.as_str()) {
        steps.push(Step::Enqueue("ocr", OCR_PRIORITY));
    }
    if row.kind == "video" && opt.video_frames {
        if opt.enqueue_ocr {
            steps.push(Step::Enqueue("ocr", OCR_PRIORITY));
        }
        if opt.enqueue_faces {
            steps.push(Step::Enqueue("faces", FACES_PRIORITY));
        }
    }
    if opt.enqueue_speech
        && (row.kind == "video" || row.kind == "audio" || SPEECH_EXT.contains(&row.ext.as_str()))
    {
        steps.push(Step::Enqueue("speech", speech_priority(&row.kind)));
    }
    // text recognised on the picture and what is said in the file are searched and checked for secrets
    // with the rest
    if let Some(ocr) = &f.ocr {
        body = with_ocr(&body, ocr);
    }

    // the date: the best of the candidates; the user's own date above all
    let date_user = extra
        .get("date_user")
        .filter(|v| truthy(Some(v)))
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some(d) = date_user.as_deref().and_then(py_fromiso) {
        cands.push((d, "user", true));
    }
    for src in ["exif", "filename"] {
        let key = format!("date_{src}");
        match cands.iter().filter(|c| c.1 == src).min_by_key(|c| c.0) {
            Some(c) => {
                extra.insert(key, json!(py_iso(&c.0)));
            }
            None => {
                extra.shift_remove(&key);
            }
        }
    }
    let best = DATE_PRIORITY.iter().find_map(|src| {
        cands
            .iter()
            .filter(|c| c.1 == *src)
            .min_by_key(|c| c.0)
            .copied()
    });
    let (taken, date_source, has_time) = match best {
        Some(b) => b,
        None => {
            let added = py_fromiso(text::head(&row.added_at, 19)).unwrap_or_default();
            (added, "import", true)
        }
    };
    let date_sig = (date_source != "import").then(|| Sig {
        facet: "Дата",
        value: taken.format("%Y-%m").to_string(),
        conf: date_reliability(date_source),
        val: Some(json!({"джерело": date_source})),
    });
    extra.insert("date_has_time".into(), json!(has_time));
    extra.insert(
        "date_reliability".into(),
        json!(date_reliability(date_source)),
    );
    let exif_d = cands.iter().find(|c| c.1 == "exif");
    let name_d = cands.iter().find(|c| c.1 == "filename");
    let dates_doubt = match (exif_d, name_d) {
        (Some(e), Some(n))
            if date_user.is_none() && (e.0 - n.0).num_milliseconds().abs() > 86_400_000 * 2 =>
        {
            Some(format!(
                "дата EXIF {} ≠ дата в назві {}",
                e.0.format("%Y-%m-%d"),
                n.0.format("%Y-%m-%d")
            ))
        }
        _ => None,
    };

    let secrets = if body.is_empty() {
        entities::Secrets::default()
    } else {
        entities::scan_secrets(&body)
    };
    let sensitive_user = sensitive_user(&extra);
    Ok(Plan {
        extra_text: row.extra_text.clone(),
        steps,
        date_sig,
        dates_doubt,
        secrets,
        sensitive_user,
        state,
        flags,
        extra,
        taken,
        date_source,
        reader: reader_used,
        search: (search_names.join(" | "), search_paths.join(" | "), body),
    })
}

/// `_store_attachment`, for each attachment: stored as its own file, both tied by a letter label.
fn store_attachments(
    writer: &Writer,
    reader: &Connection,
    fid: &str,
    origins: &[OriginRow],
    meta: &Map<String, Value>,
    attachments: &[(String, Vec<u8>)],
    steps: &mut Vec<Step>,
) -> std::result::Result<(), String> {
    let first = origins.first().ok_or("лист без походження")?;
    let created = meta
        .get("created")
        .and_then(Value::as_str)
        .and_then(py_fromiso);
    let title = meta
        .get("title")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .unwrap_or("лист");
    let letter = format!(
        "{} · {}",
        text::head(title, 120),
        fid.get(..6).unwrap_or(fid)
    );
    for (name, data) in attachments {
        let rel = format!("{}#{}", first.rel, name);
        let origin = Origin {
            name,
            origin_path: &rel,
            rel: &rel,
            mtime: created.as_ref().map(pytime::naive_timestamp),
            ctime: None,
            batch_id: first.batch_id.unwrap_or(0),
            parent_file_id: Some(fid),
            volume_id: None,
            place: None,
        };
        let (aid, _) = import::store(writer, reader, Source::Bytes(data), &origin)
            .map_err(|e| e.to_string())?;
        steps.push(Step::Letter {
            name: letter.clone(),
            attachment: aid,
        });
    }
    Ok(())
}

fn assign_signal(
    con: &Connection,
    fid: &str,
    label: &str,
    model: &str,
    conf: f64,
    value: Option<Value>,
) -> Result<()> {
    db::assign(
        con,
        fid,
        label,
        "signal",
        &Assign {
            model,
            confidence: conf,
            value,
            ..Default::default()
        },
    )
}

fn service_label(con: &Connection, name: &str) -> Result<String> {
    db::label_id(con, "service", name, None, None, None, Scope::Own)
}

/// The writer's part: every change of one parse, in Python's order. `None` when the file's data changed
/// since it was read (the caller then reads it again).
fn apply(con: &Connection, fid: &str, p: &Plan, task: Option<i64>) -> Result<Option<&'static str>> {
    let current: Option<Option<String>> = con
        .query_row("SELECT extra FROM files WHERE id=?", [fid], |r| r.get(0))
        .optional()?;
    match current {
        None => return Ok(Some("gone")),
        Some(e) if e != p.extra_text => return Ok(None),
        Some(_) => {}
    }
    con.execute(
        "DELETE FROM label_statements WHERE file_id=? AND source='signal' AND model='signal' AND solid=0",
        [fid],
    )?;
    db::clear_uncertain(con, fid, "dates")?;
    let put = |s: &Sig| -> Result<()> {
        let label = db::facet(con, s.facet, &s.value)?;
        assign_signal(con, fid, &label, "signal", s.conf, s.val.clone())
    };
    for step in &p.steps {
        match step {
            Step::Sig(s) => put(s)?,
            Step::Project { root, name } => {
                let mut props = Map::new();
                props.insert("kind".into(), json!("проєкт"));
                props.insert("project_root".into(), json!(root));
                let label = db::label_id(
                    con,
                    "collection",
                    name,
                    None,
                    Some(&props),
                    None,
                    Scope::Own,
                )?;
                assign_signal(con, fid, &label, "project", 1.0, None)?;
            }
            Step::ImageRow {
                width,
                height,
                pixel_hash,
                dhash,
            } => {
                con.execute(
                    "UPDATE files SET width=?, height=?, pixel_hash=?, dhash=? WHERE id=?",
                    params![*width as i64, *height as i64, pixel_hash, dhash, fid],
                )?;
            }
            Step::Result {
                step,
                model,
                data,
                version,
            } => {
                save_result(
                    con,
                    fid,
                    step,
                    model,
                    data,
                    &ResultMeta {
                        version: *version,
                        ..Default::default()
                    },
                )?;
            }
            Step::EnqueueClip => enqueue(con, "clip", fid, None, 30)?,
            Step::Enqueue(kind, priority) => enqueue(con, kind, fid, None, *priority)?,
            Step::ScanLabel => {
                let label = service_label(con, "Скан без тексту")?;
                assign_signal(con, fid, &label, "signal", 1.0, None)?;
            }
            Step::Letter { name, attachment } => {
                let label = db::label_id(con, "letter", name, None, None, None, Scope::Own)?;
                assign_signal(con, fid, &label, "", 1.0, None)?;
                assign_signal(con, attachment, &label, "", 1.0, None)?;
            }
        }
    }
    if let Some(s) = &p.date_sig {
        put(s)?;
    }
    if let Some(reason) = &p.dates_doubt {
        db::mark_uncertain(con, fid, "dates", reason, 0.4, None)?;
    }

    apply_sensitive(con, fid, &p.secrets, p.sensitive_user)?;

    let unparsed = service_label(con, UNPARSED)?;
    if p.state == "ok" {
        db::unassign(con, fid, &unparsed, "signal", "")?;
    } else {
        let why = p.flags.last().map(|f| json!({"чому": f}));
        assign_signal(con, fid, &unparsed, "", 1.0, why)?;
    }
    let mut extra = p.extra.clone();
    extra.insert("flags".into(), json!(p.flags));
    con.execute(
        "UPDATE files SET taken_at=?, date_source=?, parse_state=?, reader=?, reader_version=?, extra=? WHERE id=?",
        params![
            py_iso(&p.taken),
            p.date_source,
            p.state,
            p.reader.map(|r| r.0),
            p.reader.map(|r| r.1),
            dumps(&Value::Object(extra)),
            fid
        ],
    )?;
    index_search(con, fid, &p.search.0, &p.search.1, &p.search.2)?;
    if let Some(id) = task {
        con.execute(
            "UPDATE tasks SET state='done', done_at=?, attempts=attempts+1 WHERE id=?",
            params![now(), id],
        )?;
    }
    Ok(Some(p.state))
}

/// The user's own word on whether a file is sensitive (`extra.sensitive_user`), when they gave one.
pub fn sensitive_user(extra: &Map<String, Value>) -> Option<bool> {
    extra
        .contains_key("sensitive_user")
        .then(|| truthy(extra.get("sensitive_user")))
}

/// The «Чутливе» mark from the secrets found in a file's text (keys, tokens, passwords); the user's own
/// decision comes first and is never changed.
pub fn apply_sensitive(
    con: &Connection,
    fid: &str,
    found: &entities::Secrets,
    sensitive_user: Option<bool>,
) -> Result<()> {
    let sens = service_label(con, SENSITIVE)?;
    db::unassign(con, fid, &sens, "signal", "signal")?;
    db::clear_uncertain(con, fid, "secrets")?;
    let sensitive = match sensitive_user {
        Some(user) => user,
        None if !found.strong.is_empty() || !found.weak.is_empty() => {
            let kinds = if found.strong.is_empty() {
                &found.weak
            } else {
                &found.strong
            };
            let why = kinds.join(", ");
            let conf = if found.strong.is_empty() { 0.5 } else { 1.0 };
            assign_signal(
                con,
                fid,
                &sens,
                "signal",
                conf,
                Some(json!({"чому": format!("знайдено: {why}")})),
            )?;
            if found.strong.is_empty() {
                db::mark_uncertain(
                    con,
                    fid,
                    "secrets",
                    &format!("схоже на чутливе ({why}), але не напевно"),
                    0.5,
                    Some(&sens),
                )?;
            }
            true
        }
        None => false,
    };
    con.execute(
        "UPDATE files SET sensitive=? WHERE id=?",
        params![sensitive as i64, fid],
    )?;
    Ok(())
}

/// `process.index_search`: the file's row in the full-text index, with the names of its applied labels
/// (open proposals of the archive are not named; schema 9).
pub fn index_search(con: &Connection, fid: &str, name: &str, path: &str, body: &str) -> Result<()> {
    let labels: Vec<String> = {
        let mut st = con.prepare(
            "SELECT DISTINCT COALESCE(p.name || ' ', '') || l.name FROM applied_statements fl
             JOIN label_details l ON l.id=fl.label_id LEFT JOIN label_details p ON p.id=l.parent_id
             WHERE fl.file_id=? AND fl.sign=1
             AND NOT EXISTS (SELECT 1 FROM applied_statements no WHERE no.file_id=fl.file_id
                  AND no.label_id=fl.label_id AND no.source='user' AND no.sign=-1)",
        )?;
        let rows = st
            .query_map([fid], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    con.execute("DELETE FROM search WHERE file_id=?", [fid])?;
    con.execute(
        "INSERT INTO search(file_id, name, path, body, labels) VALUES(?,?,?,?,?)",
        params![fid, name, path, body, labels.join(" ")],
    )?;
    Ok(())
}

fn parse_inner(
    writer: &Writer,
    reader: &Connection,
    opt: &Options,
    fid: &str,
    task: Option<i64>,
) -> Result<String> {
    // a user's change to the file between reading and writing makes the work start over (rarely more than once)
    for _ in 0..3 {
        let f = facts(reader, fid)?;
        let plan = plan(writer, reader, opt, fid, &f)?;
        let fid_job = fid.to_string();
        let applied = writer
            .submit(Priority::Background, move |con| {
                apply(con, &fid_job, &plan, task)
            })
            .wait()?;
        if let Some(state) = applied {
            return Ok(state.to_string());
        }
    }
    Err(rusqlite::Error::InvalidQuery.into())
}

/// `process.parse_file`: read one file and put what it tells on it. Returns the parse state: `ok`,
/// `no_reader` or `error` (or `gone` when the file left the archive meanwhile).
///
/// `reader` is a read-only connection to the same archive as `writer`.
pub fn parse_file(
    writer: &Writer,
    reader: &Connection,
    opt: &Options,
    fid: &str,
) -> Result<String> {
    parse_inner(writer, reader, opt, fid, None)
}

/// A claimed task of the queue.
#[derive(Debug, Clone)]
pub struct Task {
    pub id: i64,
    pub file_id: String,
}

/// `process._claim` for parse tasks: take the most urgent queued one; tasks left running for over
/// 10 minutes (the process was stopped) go back to the queue first.
pub fn claim(writer: &Writer) -> Result<Option<Task>> {
    writer
        .submit(Priority::Background, |con| {
            con.execute(
                "UPDATE tasks SET state='queued' WHERE state='running'
                 AND julianday(started_at) < julianday('now') - 10.0/1440",
                [],
            )?;
            let task: Option<Task> = con
                .query_row(
                    "SELECT id, file_id FROM tasks WHERE state='queued' AND kind='parse' ORDER BY priority, id LIMIT 1",
                    [],
                    |r| Ok(Task { id: r.get(0)?, file_id: r.get(1)? }),
                )
                .optional()?;
            if let Some(t) = &task {
                con.execute(
                    "UPDATE tasks SET state='running', started_at=? WHERE id=? AND state='queued'",
                    params![now(), t.id],
                )?;
            }
            Ok(task)
        })
        .wait()
}

/// What a run of the parse queue did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub ok: usize,
    pub no_reader: usize,
    pub error: usize,
}

/// `process.run_queue` for parse tasks: one file at a time, each in its own write, until the queue is
/// empty, `limit` files are done or `stop` is set.
pub fn run_queue(
    writer: &Writer,
    reader: &Connection,
    opt: &Options,
    limit: Option<usize>,
    stop: &AtomicBool,
    mut progress: impl FnMut(usize, &str),
) -> Result<Counts> {
    let mut counts = Counts::default();
    let mut n = 0;
    while !stop.load(Ordering::Relaxed) {
        let Some(task) = claim(writer)? else { break };
        match parse_inner(writer, reader, opt, &task.file_id, Some(task.id)) {
            Ok(state) => match state.as_str() {
                "ok" => counts.ok += 1,
                "no_reader" => counts.no_reader += 1,
                "error" => counts.error += 1,
                _ => {
                    let id = task.id;
                    writer
                        .submit(Priority::Background, move |con| {
                            con.execute(
                                "UPDATE tasks SET state='done', done_at=?, attempts=attempts+1 WHERE id=?",
                                params![now(), id],
                            )?;
                            Ok(())
                        })
                        .wait()?;
                }
            },
            Err(e) => {
                counts.error += 1;
                let (id, msg) = (task.id, text::head(&e.to_string(), 500).to_string());
                writer
                    .submit(Priority::Background, move |con| {
                        con.execute(
                            "UPDATE tasks SET state='error', error=?, attempts=attempts+1 WHERE id=?",
                            params![msg, id],
                        )?;
                        Ok(())
                    })
                    .wait()?;
            }
        }
        n += 1;
        progress(n, &task.file_id);
        if limit.is_some_and(|l| n >= l) {
            break;
        }
    }
    Ok(counts)
}

/// `process.requeue_unparsed`: files without content that a reader now opens go back to the queue.
pub fn requeue_unparsed(writer: &Writer) -> Result<usize> {
    writer
        .submit(Priority::Background, |con| {
            let rows: Vec<(String, String, String)> = {
                let mut st = con.prepare(
                    "SELECT id, coalesce(sniffed,''), coalesce(kind,'') FROM files WHERE parse_state IN ('no_reader', 'error')",
                )?;
                let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
                rows
            };
            let mut n = 0;
            for (id, sniffed, kind) in rows {
                if readers::reader_for(&sniffed).is_some() || (kind == "image" && IMAGE_READABLE.contains(&sniffed.as_str())) {
                    enqueue(con, "parse", &id, None, 60)?;
                    n += 1;
                }
            }
            Ok(n)
        })
        .wait()
}
