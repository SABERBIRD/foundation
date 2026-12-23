//! The faces job and the same-person groups on a real archive, with a stand-in engine (the real models are
//! installed only by the setup step): the stand-in "sees" a face in every coloured square and describes it
//! by its colour, so squares of one colour are one person.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use rusqlite::Connection;
use serde_json::Value;
use skrynia_faces::align::TEMPLATE;
use skrynia_faces::detect::Face;
use skrynia_faces::engine::{normalise, FaceEngine, Levels};
use skrynia_faces::job::{self, Config};
use skrynia_faces::people::{self, FaceRef};
use skrynia_import::import::import_folder;
use skrynia_parse::parse::{self, Options};
use skrynia_parse::pillow::Raster;
use skrynia_store::{Archive, Priority, Writer};

type Square = (usize, usize, usize, [u8; 3]);

/// A 24-bit BMP, white, with coloured squares (left, top, side, colour).
fn bmp(w: usize, h: usize, squares: &[Square]) -> Vec<u8> {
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
        for &(x0, y0, side, [r, g, b]) in squares {
            if (y0..y0 + side).contains(&y) {
                for x in x0..x0 + side {
                    line[x * 3..x * 3 + 3].copy_from_slice(&[b, g, r]);
                }
            }
        }
        out.extend(line);
    }
    out
}

/// A face in every coloured square; the embedding is the colour around the middle of the aligned face.
struct StandIn {
    fail: bool,
}

impl FaceEngine for StandIn {
    fn name(&self) -> &str {
        "stand-in"
    }
    fn detect(&mut self, rgb: &Raster) -> Result<Vec<Face>, String> {
        if self.fail {
            return Err("модель облич зламана".into());
        }
        let (w, h) = (rgb.width, rgb.height);
        // not white (a video frame is never exactly white)
        let coloured =
            |x: usize, y: usize| rgb.pixels[(y * w + x) * 3..][..3].iter().any(|&c| c < 215);
        let mut seen = vec![false; w * h];
        let mut faces = Vec::new();
        for y in 0..h {
            for x in 0..w {
                if seen[y * w + x] || !coloured(x, y) {
                    continue;
                }
                // squares only: grow right and down
                let mut x1 = x;
                while x1 + 1 < w && coloured(x1 + 1, y) {
                    x1 += 1;
                }
                let mut y1 = y;
                while y1 + 1 < h && coloured(x, y1 + 1) {
                    y1 += 1;
                }
                for yy in y..=y1 {
                    for xx in x..=x1 {
                        seen[yy * w + xx] = true;
                    }
                }
                let (bw, bh) = ((x1 - x + 1) as f32, (y1 - y + 1) as f32);
                let mut landmarks = [[0f32; 2]; 5];
                for (p, t) in landmarks.iter_mut().zip(TEMPLATE) {
                    *p = [x as f32 + t[0] / 112.0 * bw, y as f32 + t[1] / 112.0 * bh];
                }
                faces.push(Face {
                    bbox: [x as f32, y as f32, bw, bh],
                    landmarks,
                    score: 0.95,
                });
            }
        }
        Ok(faces)
    }
    fn embed(&mut self, face: &Raster) -> Result<Vec<f32>, String> {
        let i = (60 * 112 + 56) * 3;
        let mut v: Vec<f32> = face.pixels[i..i + 3]
            .iter()
            .map(|c| f32::from(*c) - 128.0)
            .collect();
        normalise(&mut v);
        Ok(v)
    }
}

const RED: [u8; 3] = [200, 30, 30];
const RED2: [u8; 3] = [210, 40, 20];
const BLUE: [u8; 3] = [30, 30, 200];
const GREEN: [u8; 3] = [30, 200, 30];

fn fid(con: &Connection, name: &str) -> String {
    con.query_row(
        "SELECT file_id FROM origins WHERE rel LIKE ?",
        [format!("%{name}")],
        |r| r.get(0),
    )
    .unwrap()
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

/// The groups as kept, each as the names of its pictures, in order.
fn groups(reader: &Connection, names: &[(String, &str)]) -> Vec<(Option<String>, Vec<String>)> {
    let g = people::groups(reader).unwrap();
    let name = |file: &str| {
        names
            .iter()
            .find(|(f, _)| f == file)
            .map(|(_, n)| n.to_string())
            .unwrap()
    };
    g["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            (
                g["person"].as_str().map(str::to_string),
                g["faces"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| name(f["file"].as_str().unwrap()))
                    .collect(),
            )
        })
        .collect()
}

fn face_in(reader: &Connection, file: &str, colour_x: f32) -> FaceRef {
    let data: String = reader
        .query_row(
            "SELECT data FROM results WHERE file_id=? AND step='faces'",
            [file],
            |r| r.get(0),
        )
        .unwrap();
    let v: Value = serde_json::from_str(&data).unwrap();
    let (index, f) = v["faces"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .find(|(_, f)| f["box"][0].as_f64().unwrap() as f32 == colour_x)
        .unwrap();
    let r = serde_json::json!({"file": file, "index": index, "box": f["box"].clone()});
    FaceRef::from_json(&r).unwrap()
}

fn refresh(writer: &Writer, reader: &Connection) -> people::Summary {
    people::refresh(writer, reader, Levels::default()).unwrap()
}

#[test]
fn faces_are_found_grouped_and_named_only_by_the_user() {
    let src = tempfile::tempdir().unwrap();
    let folder = src.path().join("фото");
    std::fs::create_dir_all(&folder).unwrap();
    let pics: [(&str, Vec<Square>); 7] = [
        ("p1.bmp", vec![(10, 10, 60, RED), (100, 10, 60, BLUE)]),
        ("p2.bmp", vec![(20, 20, 64, RED2)]),
        ("p3.bmp", vec![(30, 5, 70, RED)]),
        ("p4.bmp", vec![(5, 30, 50, BLUE)]),
        ("p5.bmp", vec![(40, 40, 60, GREEN)]),
        ("p6.bmp", vec![(40, 40, 10, RED)]), // too small to tell
        ("p7.bmp", vec![]),
    ];
    for (name, squares) in &pics {
        std::fs::write(folder.join(name), bmp(200, 120, squares)).unwrap();
    }
    let (_dir, writer, reader, db) = setup(&folder);
    let stop = AtomicBool::new(false);
    let names: Vec<(String, &str)> = pics.iter().map(|(n, _)| (fid(&reader, n), *n)).collect();

    // reading the files queues the pictures for faces
    let mut opt = Options::for_archive(&db);
    opt.enqueue_faces = true;
    parse::run_queue(&writer, &reader, &opt, None, &stop, |_, _| {}).unwrap();
    let queued: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE kind='faces' AND state='queued'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(queued, 7);

    // a broken model stops the run and the picture goes back to the queue
    let mut broken = StandIn { fail: true };
    let c = job::run_queue(
        &writer,
        &reader,
        &mut broken,
        &Config::default(),
        None,
        &stop,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(c.engine_error.as_deref(), Some("модель облич зламана"));
    let queued: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE kind='faces' AND state='queued'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(queued, 7);

    let mut engine = StandIn { fail: false };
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
    assert_eq!((c.with_faces, c.without, c.faces, c.failed), (5, 2, 6, 0));
    assert_eq!(job::queue_all(&writer).unwrap(), 0);
    let p6: String = reader
        .query_row(
            "SELECT data FROM results WHERE file_id=? AND step='faces'",
            [fid(&reader, "p6.bmp")],
            |r| r.get(0),
        )
        .unwrap();
    let p6: Value = serde_json::from_str(&p6).unwrap();
    assert_eq!(p6["small"], 1);
    let p1: String = reader
        .query_row(
            "SELECT data FROM results WHERE file_id=? AND step='faces'",
            [fid(&reader, "p1.bmp")],
            |r| r.get(0),
        )
        .unwrap();
    let p1: Value = serde_json::from_str(&p1).unwrap();
    assert_eq!(
        p1["faces"][0]["box"],
        serde_json::json!([10.0, 10.0, 60.0, 60.0])
    );
    assert_eq!(p1["faces"][1]["box"][0], 100.0);
    assert!(p1["faces"][0]["turn"].as_f64().unwrap() < 0.05);

    // proposals only: two groups, nobody named, no label anywhere
    let s = refresh(&writer, &reader);
    assert_eq!(
        (s.faces, s.groups, s.named_groups, s.proposals),
        (6, 2, 0, 0)
    );
    let g = groups(&reader, &names);
    assert_eq!(g[0].0, None);
    let mut red = g[0].1.clone();
    red.sort();
    assert_eq!(red, ["p1.bmp", "p2.bmp", "p3.bmp"]);
    let mut blue = g[1].1.clone();
    blue.sort();
    assert_eq!(blue, ["p1.bmp", "p4.bmp"]);
    let labels: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM file_labels WHERE properties LIKE '%\"faces\"%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(labels, 0);

    // he names two of the red faces «Мама»: the third is proposed, with the named faces as reasons
    let (p1f, p2f, p3f) = (
        face_in(&reader, &fid(&reader, "p1.bmp"), 10.0),
        face_in(&reader, &fid(&reader, "p2.bmp"), 20.0),
        face_in(&reader, &fid(&reader, "p3.bmp"), 30.0),
    );
    let (a, b) = (p1f.clone(), p3f.clone());
    let mama = writer
        .submit(Priority::User, move |con| {
            people::name_faces(con, &[a, b], "Мама")
        })
        .wait()
        .unwrap();
    let kind: String = reader
        .query_row(
            "SELECT json_extract(extra,'$.kind') FROM label_details WHERE id=?",
            [&mama],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kind, "людина");
    let (solid, sign, props): (i64, i64, String) = reader
        .query_row(
            "SELECT solid, sign, value FROM label_statements WHERE file_id=? AND label_id=? AND source='user'",
            [p1f.file.as_str(), mama.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((solid, sign), (1, 1));
    assert!(props.contains("\"faces\""));
    let s = refresh(&writer, &reader);
    assert_eq!((s.named_groups, s.proposals), (1, 1));
    let all = people::groups(&reader).unwrap();
    let named = &all["groups"][0];
    assert_eq!(named["person"], mama.as_str());
    let proposal = &named["proposals"][0];
    assert_eq!(proposal["face"]["file"], p2f.file.as_str());
    assert_eq!(proposal["level"], "майже напевно та сама людина");
    assert_eq!(proposal["reasons"].as_array().unwrap().len(), 2);
    // p2 itself got no label: a proposal is not a statement
    let p2_labels: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM file_labels WHERE file_id=? AND label_id=?",
            [p2f.file.as_str(), mama.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(p2_labels, 0);

    // he says p2 is not her: it leaves the group and is never proposed again
    let (face, label) = (p2f.clone(), mama.clone());
    writer
        .submit(Priority::User, move |con| {
            people::not_person(con, &face, &label)
        })
        .wait()
        .unwrap();
    let s = refresh(&writer, &reader);
    assert_eq!(s.proposals, 0);
    let mut g = groups(&reader, &names);
    g[0].1.sort();
    assert_eq!(
        g[0],
        (Some(mama.clone()), vec!["p1.bmp".into(), "p3.bmp".into()])
    );

    // he says the two blue faces are two people: that group is gone
    let (x, y) = (
        face_in(&reader, &fid(&reader, "p1.bmp"), 100.0),
        face_in(&reader, &fid(&reader, "p4.bmp"), 5.0),
    );
    writer
        .submit(Priority::User, move |con| people::apart(con, &x, &y))
        .wait()
        .unwrap();
    let s = refresh(&writer, &reader);
    assert_eq!(s.groups, 1);

    // he changes his mind about p2 and names it: the "not her" statement is dropped
    let face = p2f.clone();
    writer
        .submit(Priority::User, move |con| {
            people::name_faces(con, &[face], "Мама")
        })
        .wait()
        .unwrap();
    let s = refresh(&writer, &reader);
    assert_eq!((s.named_groups, s.proposals), (1, 0));
    let g = groups(&reader, &names);
    assert_eq!(g[0].1.len(), 3);
    let decisions: String = reader
        .query_row(
            "SELECT value FROM meta WHERE key='face_decisions'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let d: Value = serde_json::from_str(&decisions).unwrap();
    assert_eq!(d["not"].as_array().unwrap().len(), 0);
    assert_eq!(d["apart"].as_array().unwrap().len(), 1);

    // taking back one named face keeps the file's other statement about her
    let (face, label) = (p1f.clone(), mama.clone());
    writer
        .submit(Priority::User, move |con| {
            people::not_person(con, &face, &label)
        })
        .wait()
        .unwrap();
    let left: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM file_labels WHERE file_id=? AND label_id=? AND provenance='user'",
            [p1f.file.as_str(), mama.as_str()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0, "p1 had only that face of her");
    let journal: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM journal WHERE action IN ('mark','face-not','face-apart')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(journal, 6);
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
fn a_person_in_a_video_is_one_face_followed_through_it() {
    let Some(ff) = ffmpeg() else {
        eprintln!("ffmpeg not found: skipped");
        return;
    };
    let src = tempfile::tempdir().unwrap();
    let folder = src.path().join("відео");
    std::fs::create_dir_all(&folder).unwrap();
    // a red "face" walking across the whole clip, a blue one from the 6th second
    let status = std::process::Command::new(&ff)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-filter_complex",
        ])
        .arg(
            "color=c=white:s=320x240:r=10:d=12[bg];color=c=0xC81E1E:s=64x64:r=10:d=12[red];\
             [bg][red]overlay=x='20+10*t':y=40,\
             drawbox=x=220:y=150:w=60:h=60:color=0x1E1EC8:t=fill:enable='gte(t,6)'",
        )
        .args(["-c:v", "libx264", "-pix_fmt", "yuv444p", "-crf", "10"])
        .arg(folder.join("прогулянка.mp4"))
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::write(folder.join("фото.bmp"), bmp(200, 120, &[(20, 20, 64, RED)])).unwrap();
    let (_dir, writer, reader, db) = setup(&folder);
    let stop = AtomicBool::new(false);

    let mut opt = Options::for_archive(&db);
    opt.enqueue_faces = true;
    opt.video_frames = true;
    parse::run_queue(&writer, &reader, &opt, None, &stop, |_, _| {}).unwrap();
    let mut engine = StandIn { fail: false };

    // without ffmpeg the video waits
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
    assert_eq!((c.with_faces, c.waiting), (1, 1));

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
    let id = fid(&reader, "прогулянка.mp4");
    assert_eq!((c.with_faces, c.faces, c.waiting, c.failed), (1, 2, 0, 0));
    let data: String = reader
        .query_row(
            "SELECT data FROM results WHERE file_id=? AND step='faces'",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    let v: Value = serde_json::from_str(&data).unwrap();
    assert_eq!(v["kind"], "video");
    assert_eq!(v["frames_read"], 6);
    let times: Vec<Vec<f64>> = v["faces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            f["times"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.as_f64().unwrap())
                .collect()
        })
        .collect();
    assert_eq!(
        times,
        [vec![0.0, 2.0, 4.0, 6.0, 8.0, 10.0], vec![6.0, 8.0, 10.0]]
    );

    // the red one in the video and on the photo: one proposed group, named by nobody (a face seen once is
    // not a group)
    let s = refresh(&writer, &reader);
    assert_eq!((s.faces, s.groups, s.named_groups), (3, 1, 0));
    let photo = fid(&reader, "фото.bmp");
    let names = [(photo, "фото"), (id, "відео")];
    let mut found = groups(&reader, &names);
    found.iter_mut().for_each(|g| g.1.sort());
    assert_eq!(
        found,
        [(None, vec!["відео".to_string(), "фото".to_string()])]
    );
}

/// One person on most of the faces, as in one family's archive: the archive keeps the model's own level
/// and does not raise it from random pairs, which here are mostly that person (2026-12-23,
/// notes/clustering-compare.md: a raised level left almost no group).
#[test]
fn one_person_on_most_faces_is_still_one_group() {
    let src = tempfile::tempdir().unwrap();
    let folder = src.path().join("родина");
    std::fs::create_dir_all(&folder).unwrap();
    let mut names = Vec::new();
    for i in 0..60usize {
        let name = format!("f{i:02}.bmp");
        // the same person in slightly different light; each picture differs, so none is a copy
        let colour = if i % 2 == 0 { RED } else { RED2 };
        std::fs::write(
            folder.join(&name),
            bmp(200, 120, &[(5 + i, 10, 60, colour)]),
        )
        .unwrap();
        names.push(name);
    }
    for (i, colour) in [BLUE, GREEN].into_iter().enumerate() {
        let name = format!("x{i}.bmp");
        std::fs::write(folder.join(&name), bmp(200, 120, &[(20, 20, 60, colour)])).unwrap();
        names.push(name);
    }
    let (_dir, writer, reader, db) = setup(&folder);
    let stop = AtomicBool::new(false);
    let mut opt = Options::for_archive(&db);
    opt.enqueue_faces = true;
    parse::run_queue(&writer, &reader, &opt, None, &stop, |_, _| {}).unwrap();
    let mut engine = StandIn { fail: false };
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
    let ids: Vec<(String, &str)> = names
        .iter()
        .map(|n| (fid(&reader, n), n.as_str()))
        .collect();
    let s = refresh(&writer, &reader);
    assert_eq!(s.faces, 62);
    let g = groups(&reader, &ids);
    assert_eq!(g.len(), 1, "one group, not one per shade");
    assert_eq!(g[0].1.len(), 60);
    assert!(g[0].1.iter().all(|n| n.starts_with('f')));
}
