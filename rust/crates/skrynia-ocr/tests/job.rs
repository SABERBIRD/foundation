//! The text-recognition job on a real archive, with a stand-in engine (the real models are installed only
//! by the setup step): the stand-in "sees" text where the picture is dark and "reads" the lines it is given.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use rusqlite::Connection;
use serde_json::Value;
use skrynia_import::import::import_folder;
use skrynia_ocr::job::{self, Counts};
use skrynia_ocr::pipeline::{Config, Engine, Tensor};
use skrynia_parse::parse::{self, Options};
use skrynia_store::{Archive, Writer};

/// A 24-bit BMP, white, with black bars at the given rectangles.
fn bmp(w: usize, h: usize, bars: &[(usize, usize, usize, usize)]) -> Vec<u8> {
    let row = (w * 3).div_ceil(4) * 4;
    let mut out = Vec::new();
    out.extend(b"BM");
    out.extend(((54 + row * h) as u32).to_le_bytes());
    out.extend([0; 4]);
    out.extend(54u32.to_le_bytes());
    out.extend(40u32.to_le_bytes());
    out.extend((w as i32).to_le_bytes());
    out.extend((h as i32).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(24u16.to_le_bytes());
    out.extend([0; 24]);
    for y in (0..h).rev() {
        let mut line = vec![255u8; row];
        for &(x0, y0, x1, y1) in bars {
            if (y0..y1).contains(&y) {
                for x in x0..x1 {
                    line[x * 3..x * 3 + 3].fill(0);
                }
            }
        }
        out.extend(line);
    }
    out
}

/// Text wherever the picture is dark; each line read in turn from `lines`.
struct StandIn {
    charset: Vec<String>,
    lines: Vec<String>,
    next: usize,
    fail: bool,
}

impl StandIn {
    fn new(lines: &[&str]) -> Self {
        let mut chars: Vec<String> = lines
            .iter()
            .flat_map(|l| l.chars().filter(|c| *c != ' ').map(|c| c.to_string()))
            .collect();
        chars.sort();
        chars.dedup();
        let charset = std::iter::once("blank".to_string())
            .chain(chars)
            .chain(std::iter::once(" ".to_string()))
            .collect();
        Self {
            charset,
            lines: lines.iter().map(|s| s.to_string()).collect(),
            next: 0,
            fail: false,
        }
    }
}

impl Engine for StandIn {
    fn name(&self) -> &str {
        "stand-in"
    }
    fn charset(&self) -> &[String] {
        &self.charset
    }
    fn detect(&mut self, input: &Tensor) -> Result<Tensor, String> {
        if self.fail {
            return Err("модель зламана".into());
        }
        let (h, w) = (input.shape[2], input.shape[3]);
        // channel 0 (blue) of a black pixel normalises to (0 − 0.485) / 0.229 ≈ −2.1
        let data = input.data[..w * h]
            .iter()
            .map(|&v| if v < -1.0 { 0.95 } else { 0.0 })
            .collect();
        self.next = 0;
        Ok(Tensor {
            shape: vec![1, 1, h, w],
            data,
        })
    }
    fn recognize(&mut self, input: &Tensor) -> Result<Tensor, String> {
        let steps = input.shape[3] / 8;
        let classes = self.charset.len();
        let text: Vec<char> = self
            .lines
            .get(self.next)
            .map(|l| l.chars().collect())
            .unwrap_or_default();
        self.next += 1;
        let mut data = vec![0.001; steps * classes];
        // each character on its own step, a blank between: steps 0, 2, 4 …
        for t in 0..steps {
            data[t * classes] = 0.99;
        }
        for (i, c) in text.iter().enumerate() {
            let t = 2 * i;
            if t >= steps {
                break;
            }
            let k = self
                .charset
                .iter()
                .position(|s| *s == c.to_string())
                .unwrap();
            data[t * classes] = 0.001;
            data[t * classes + k] = 0.97;
        }
        Ok(Tensor {
            shape: vec![1, steps, classes],
            data,
        })
    }
}

fn fid(con: &Connection, name: &str) -> String {
    con.query_row(
        "SELECT file_id FROM origins WHERE rel LIKE ?",
        [format!("%{name}")],
        |r| r.get(0),
    )
    .unwrap()
}

fn one<T: rusqlite::types::FromSql>(con: &Connection, sql: &str, p: &str) -> T {
    con.query_row(sql, [p], |r| r.get(0)).unwrap()
}

fn setup(src: &Path) -> (tempfile::TempDir, Writer, Connection, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("дані");
    std::fs::create_dir_all(&data).unwrap();
    let db = data.join("skrynia.sqlite");
    let mut archive = Archive::create(&db).unwrap();
    archive.ensure_defaults(&data.join("Оригінали")).unwrap();
    let writer = Writer::start(archive);
    import_folder(&writer, &data, src, |_| {}).unwrap();
    let reader = Archive::reader(&db).unwrap();
    (dir, writer, reader, db)
}

#[test]
fn text_on_a_picture_is_found_searched_and_checked() {
    let src = tempfile::tempdir().unwrap();
    let folder = src.path().join("скріни");
    std::fs::create_dir_all(&folder).unwrap();
    // two lines of "text": one at the top, one lower down
    std::fs::write(
        folder.join("wifi.bmp"),
        bmp(400, 200, &[(20, 20, 300, 44), (20, 120, 200, 140)]),
    )
    .unwrap();
    std::fs::write(folder.join("blank.bmp"), bmp(200, 100, &[])).unwrap();
    std::fs::write(folder.join("broken.bmp"), b"BM this is not a picture").unwrap();
    let (_dir, writer, reader, db) = setup(&folder);
    let stop = AtomicBool::new(false);

    // reading the files queues the pictures for text recognition
    let mut opt = Options::for_archive(&db);
    opt.enqueue_ocr = true;
    parse::run_queue(&writer, &reader, &opt, None, &stop, |_, _| {}).unwrap();
    let queued: i64 = one(
        &reader,
        "SELECT COUNT(*) FROM tasks WHERE kind=? AND state='queued'",
        "ocr",
    );
    assert_eq!(queued, 2, "the broken picture is not queued");
    // the broken one is queued by hand, to see the job survive it
    skrynia_store::queue::enqueue(
        &Connection::open(&db).unwrap(),
        "ocr",
        &fid(&reader, "broken.bmp"),
        None,
        40,
    )
    .unwrap_err(); // outside a write: refused
    let broken = fid(&reader, "broken.bmp");
    writer
        .submit(skrynia_store::Priority::User, move |con| {
            skrynia_store::queue::enqueue(con, "ocr", &broken, None, 40)
        })
        .wait()
        .unwrap();

    let mut engine = StandIn::new(&["пароль: Qwerty123", "Київ 2019"]);
    let c = job::run_queue(
        &writer,
        &reader,
        &mut engine,
        &Config::default(),
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(
        c,
        Counts {
            text: 1,
            empty: 1,
            failed: 1,
            engine_error: None,
            waiting: 0
        }
    );

    let id = fid(&reader, "wifi.bmp");
    let res: Value = serde_json::from_str(&one::<String>(
        &reader,
        "SELECT data FROM results WHERE file_id=? AND step='ocr'",
        &id,
    ))
    .unwrap();
    assert_eq!(res["text"], "пароль: Qwerty123\nКиїв 2019");
    assert_eq!(res["width"], 400);
    let lines = res["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 2);
    // the first line's box covers the top bar (grown a little), on the original picture
    let b = &lines[0]["box"];
    assert!(
        b[0][0].as_f64().unwrap() < 20.0 && b[1][0].as_f64().unwrap() > 300.0,
        "{b}"
    );
    assert!(
        b[0][1].as_f64().unwrap() < 20.0 && b[2][1].as_f64().unwrap() > 44.0,
        "{b}"
    );
    // words, each with its own box, left to right inside the line
    let words = lines[0]["words"].as_array().unwrap();
    assert_eq!(words.len(), 2);
    assert_eq!(words[0]["text"], "пароль:");
    assert_eq!(words[1]["text"], "Qwerty123");
    assert!(words[0]["box"][1][0].as_f64() < words[1]["box"][0][0].as_f64());
    assert!(words[0]["box"][0][0].as_f64().unwrap() >= b[0][0].as_f64().unwrap());

    // the picture is found by the words on it, and the password on it marks it sensitive
    let found: String = one(
        &reader,
        "SELECT file_id FROM search WHERE search MATCH ?",
        "Київ",
    );
    assert_eq!(found, id);
    let sensitive: i64 = one(&reader, "SELECT sensitive FROM files WHERE id=?", &id);
    assert_eq!(sensitive, 1);
    let blank = fid(&reader, "blank.bmp");
    let empty: Value = serde_json::from_str(&one::<String>(
        &reader,
        "SELECT data FROM results WHERE file_id=? AND step='ocr'",
        &blank,
    ))
    .unwrap();
    assert_eq!(empty["lines"], serde_json::json!([]));
    let err: String = one(
        &reader,
        "SELECT error FROM tasks WHERE kind='ocr' AND file_id=?",
        &fid(&reader, "broken.bmp"),
    );
    assert!(err.starts_with("не вдалося відкрити зображення"), "{err}");

    // reading the file again keeps the recognised text in search and the mark
    writer
        .submit(skrynia_store::Priority::User, {
            let id = id.clone();
            move |con| skrynia_store::queue::enqueue(con, "parse", &id, None, 10)
        })
        .wait()
        .unwrap();
    parse::run_queue(
        &writer,
        &reader,
        &Options::for_archive(&db),
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();
    let body: String = one(&reader, "SELECT body FROM search WHERE file_id=?", &id);
    assert!(body.ends_with("пароль: Qwerty123\nКиїв 2019"), "{body:?}");
    assert_eq!(
        one::<i64>(&reader, "SELECT sensitive FROM files WHERE id=?", &id),
        1
    );

    // reading the picture again replaces the old text instead of adding it twice
    job::hurry(&writer, &id).wait().unwrap();
    let mut engine = StandIn::new(&["Львів 2020", "квиток"]);
    job::run_queue(
        &writer,
        &reader,
        &mut engine,
        &Config::default(),
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();
    let body: String = one(&reader, "SELECT body FROM search WHERE file_id=?", &id);
    assert!(
        !body.contains("Київ") && body.contains("Львів 2020\nквиток"),
        "{body:?}"
    );
    // no password on it any more: no longer sensitive
    assert_eq!(
        one::<i64>(&reader, "SELECT sensitive FROM files WHERE id=?", &id),
        0
    );
}

#[test]
fn a_broken_model_stops_the_run_and_keeps_the_pictures_queued() {
    let src = tempfile::tempdir().unwrap();
    let folder = src.path().join("фото");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("a.bmp"), bmp(100, 60, &[(10, 10, 80, 30)])).unwrap();
    std::fs::write(folder.join("b.bmp"), bmp(100, 60, &[(10, 20, 70, 40)])).unwrap();
    let (_dir, writer, reader, db) = setup(&folder);
    let stop = AtomicBool::new(false);
    parse::run_queue(
        &writer,
        &reader,
        &Options::for_archive(&db),
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();
    // an archive read before the models were installed: everything is queued at once
    assert_eq!(job::queue_all(&writer).unwrap(), 2);
    let mut engine = StandIn::new(&["x"]);
    engine.fail = true;
    let c = job::run_queue(
        &writer,
        &reader,
        &mut engine,
        &Config::default(),
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(c.engine_error.as_deref(), Some("модель зламана"));
    let queued: i64 = one(
        &reader,
        "SELECT COUNT(*) FROM tasks WHERE kind=? AND state='queued'",
        "ocr",
    );
    assert_eq!(queued, 2);
    // fixed: both are read, and queue_all finds nothing left
    engine.fail = false;
    let c = job::run_queue(
        &writer,
        &reader,
        &mut engine,
        &Config::default(),
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(c.text + c.empty, 2);
    assert_eq!(job::queue_all(&writer).unwrap(), 0);
}

fn ffmpeg() -> Option<std::path::PathBuf> {
    let found = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|p| {
                p.join(if cfg!(windows) {
                    "ffmpeg.exe"
                } else {
                    "ffmpeg"
                })
            })
            .find(|p| p.is_file())
    });
    if found.is_none() && std::env::var("SKRYNIA_REQUIRE_FFMPEG").as_deref() == Ok("1") {
        panic!("ffmpeg is required (SKRYNIA_REQUIRE_FFMPEG=1) but not on PATH");
    }
    found
}

#[test]
fn text_in_a_video_is_read_from_its_frames() {
    let Some(ff) = ffmpeg() else {
        eprintln!("ffmpeg not found: skipped");
        return;
    };
    let src = tempfile::tempdir().unwrap();
    let folder = src.path().join("відео");
    std::fs::create_dir_all(&folder).unwrap();
    // a sign for 4 seconds, nothing for 4, then the sign and a second line for 4
    let status = std::process::Command::new(&ff)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg(
            "color=c=white:s=320x240:r=10:d=12,\
             drawbox=x=20:y=20:w=200:h=24:color=black:t=fill:enable='lt(t,4)+gte(t,8)',\
             drawbox=x=20:y=120:w=150:h=20:color=black:t=fill:enable='gte(t,8)'",
        )
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(folder.join("вокзал.mp4"))
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::write(folder.join("знак.bmp"), bmp(200, 80, &[(10, 10, 150, 30)])).unwrap();
    let (_dir, writer, reader, db) = setup(&folder);
    let stop = AtomicBool::new(false);

    let mut opt = Options::for_archive(&db);
    opt.enqueue_ocr = true;
    opt.video_frames = true;
    parse::run_queue(&writer, &reader, &opt, None, &stop, |_, _| {}).unwrap();
    let id = fid(&reader, "вокзал.mp4");
    let queued: i64 = one(
        &reader,
        "SELECT COUNT(*) FROM tasks WHERE kind='ocr' AND state='queued' AND file_id=?",
        &id,
    );
    assert_eq!(queued, 1);

    // without ffmpeg the video waits; the picture is read
    let mut engine = StandIn::new(&["ВИХІД 3", "каса"]);
    let c = job::run_queue(
        &writer,
        &reader,
        &mut engine,
        &Config::default(),
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();
    assert_eq!((c.text, c.waiting), (1, 1));
    assert_eq!(
        job::queue_all(&writer).unwrap(),
        1,
        "the video is still waiting"
    );

    let videos = job::Videos {
        tools: skrynia_media::tools::Tools::with_ffmpeg(Some(ff)),
        ..Default::default()
    };
    let c = job::run_queue_with(
        &writer,
        &reader,
        &mut engine,
        &Config::default(),
        &videos,
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();
    assert_eq!((c.text, c.waiting, c.failed), (1, 0, 0));
    let res: Value = serde_json::from_str(&one::<String>(
        &reader,
        "SELECT data FROM results WHERE file_id=? AND step='ocr'",
        &id,
    ))
    .unwrap();
    assert_eq!(res["kind"], "video");
    assert_eq!(res["frames_read"], 6);
    // a frame is kept only when its text changes: at 0 and at 8 seconds
    let at: Vec<f64> = res["frames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["at"].as_f64().unwrap())
        .collect();
    assert_eq!(at, [0.0, 8.0]);
    assert_eq!(res["text"], "ВИХІД 3\nкаса");
    assert_eq!(res["frames"][1]["lines"].as_array().unwrap().len(), 2);
    let body: String = one(&reader, "SELECT body FROM search WHERE file_id=?", &id);
    assert!(body.contains("ВИХІД 3\nкаса"), "{body:?}");
    assert_eq!(job::queue_all(&writer).unwrap(), 0);
}
