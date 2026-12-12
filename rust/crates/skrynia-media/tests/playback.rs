//! Playback copies made with a real ffmpeg. The test videos are made by the ffmpeg on this computer (found
//! on PATH, for the test only; Скриня itself uses only the one the setup step installs). Without ffmpeg the
//! test is skipped, unless SKRYNIA_REQUIRE_FFMPEG=1.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use skrynia_import::import::import_folder;
use skrynia_import::media;
use skrynia_media::playback::{self, Counts, Serve};
use skrynia_media::tools::Tools;
use skrynia_store::{Archive, Writer};

fn ffmpeg() -> Option<PathBuf> {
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

fn make(ffmpeg: &Path, out: &Path, args: &[&str]) {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=25:duration=1",
        ])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=1"])
        .args(["-shortest"])
        .args(args)
        .arg(out);
    let status = cmd.status().unwrap();
    assert!(status.success(), "making {}", out.display());
}

fn fid_of(con: &rusqlite::Connection, name: &str) -> String {
    con.query_row(
        "SELECT file_id FROM origins WHERE rel LIKE ?",
        [format!("%{name}")],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn videos_that_do_not_play_get_copies_that_do() {
    let Some(ff) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("відео");
    std::fs::create_dir_all(&src).unwrap();
    // an older phone MOV: H.264 + AAC, plays as it is
    make(
        &ff,
        &src.join("h264.mov"),
        &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"],
    );
    // a camera MOV with PCM sound: only the sound changes
    make(
        &ff,
        &src.join("pcm.mov"),
        &[
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "pcm_s16le",
        ],
    );
    // an iPhone MOV: HEVC, re-encoded
    make(
        &ff,
        &src.join("iphone.mov"),
        &[
            "-c:v",
            "libx265",
            "-x265-params",
            "log-level=error",
            "-tag:v",
            "hvc1",
            "-c:a",
            "aac",
        ],
    );
    // ProRes from an editor
    make(
        &ff,
        &src.join("prores.mov"),
        &["-c:v", "prores_ks", "-c:a", "pcm_s16le"],
    );
    // AVI from an old camera
    make(
        &ff,
        &src.join("old.avi"),
        &["-c:v", "mjpeg", "-c:a", "pcm_s16le"],
    );

    let data = dir.path().join("дані");
    std::fs::create_dir_all(&data).unwrap();
    let db = data.join("skrynia.sqlite");
    let mut archive = Archive::create(&db).unwrap();
    archive.ensure_defaults(&data.join("Оригінали")).unwrap();
    let writer = Writer::start(archive);
    let stats = import_folder(&writer, &data, &src, |_| {}).unwrap();
    assert_eq!(stats.new, 5);
    let reader = Archive::reader(&db).unwrap();
    // reading the files queues every video for its playback check
    let mut opt = skrynia_parse::parse::Options::for_archive(&db);
    opt.enqueue_playback = true;
    let stop = AtomicBool::new(false);
    skrynia_parse::parse::run_queue(&writer, &reader, &opt, None, &stop, |_, _| {}).unwrap();
    let queued: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE kind='playback' AND state='queued'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(queued, 5);
    assert_eq!(playback::queue_all(&writer).unwrap(), 5);

    let id = |n: &str| fid_of(&reader, n);
    // before any copy: the H.264 MOV plays at once, the rest wait
    assert!(matches!(
        playback::serve(&reader, &data, &id("h264.mov")).unwrap(),
        Serve::Play {
            mime: "video/mp4",
            ..
        }
    ));
    assert_eq!(
        playback::serve(&reader, &data, &id("iphone.mov")).unwrap(),
        Serve::Waiting
    );

    // without the setup step nothing is downloaded or made: the copies wait in the queue
    let none = Tools::with_ffmpeg(None);
    let c = playback::run_queue(&writer, &reader, &none, &data, None, &stop, |_, _| {}).unwrap();
    assert_eq!(
        c,
        Counts {
            original: 1,
            waiting_for_setup: 4,
            ..Default::default()
        }
    );

    // the user opens the iPhone video: it goes first
    playback::hurry(&writer, &id("iphone.mov")).wait().unwrap();
    let mut order = Vec::new();
    let tools = Tools::with_ffmpeg(Some(ff.clone()));
    let c = playback::run_queue(&writer, &reader, &tools, &data, None, &stop, |_, f| {
        order.push(f.to_string())
    })
    .unwrap();
    assert_eq!(c.copied, 4, "{c:?}");
    assert_eq!(c.failed, 0);
    assert_eq!(order[0], id("iphone.mov"));

    for (name, action) in [
        ("pcm.mov", "remux"),
        ("iphone.mov", "transcode"),
        ("prores.mov", "transcode"),
        ("old.avi", "transcode"),
    ] {
        let Serve::Play { path, mime } = playback::serve(&reader, &data, &id(name)).unwrap() else {
            panic!("{name} does not play");
        };
        assert_eq!(mime, "video/mp4");
        assert!(path.starts_with(data.join("кеш").join("відео")));
        let codecs = media::codecs(&path).unwrap();
        assert_eq!(codecs.video, ["avc1"], "{name}");
        assert_eq!(codecs.audio, ["mp4a"], "{name}");
        assert_eq!(media::probe(&path), media::Playback::AsMp4);
        let res: serde_json::Value = serde_json::from_str(
            &reader
                .query_row(
                    "SELECT data FROM results WHERE file_id=? AND step='playback'",
                    [id(name)],
                    |r| r.get::<_, String>(0),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(res["action"], action, "{name}");
    }
    // the remux keeps the picture bit for bit: the video stream is copied
    let remux: serde_json::Value = serde_json::from_str(
        &reader
            .query_row(
                "SELECT data FROM results WHERE file_id=? AND step='playback'",
                [id("pcm.mov")],
                |r| r.get::<_, String>(0),
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(remux["encoder"], "copy");
    // the originals are untouched, nothing is left half-made, and the queue is empty
    let leftovers: Vec<_> = walk(&data.join("кеш"))
        .into_iter()
        .filter(|p| !p.to_string_lossy().ends_with(".mp4") || p.to_string_lossy().contains(".part"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    let queued: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE kind='playback' AND state<>'done'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(queued, 0);

    // a cleared cache: the copy is made again when asked
    std::fs::remove_dir_all(data.join("кеш")).unwrap();
    assert_eq!(
        playback::serve(&reader, &data, &id("iphone.mov")).unwrap(),
        Serve::Waiting
    );
    playback::hurry(&writer, &id("iphone.mov")).wait().unwrap();
    // a stop set before the run takes nothing
    let stopped = AtomicBool::new(true);
    let c =
        playback::run_queue(&writer, &reader, &tools, &data, None, &stopped, |_, _| {}).unwrap();
    assert_eq!(c, Counts::default());
    let c = playback::run_queue(&writer, &reader, &tools, &data, None, &stop, |_, _| {}).unwrap();
    assert_eq!(c.copied, 1);
    assert!(matches!(
        playback::serve(&reader, &data, &id("iphone.mov")).unwrap(),
        Serve::Play { .. }
    ));
}

#[test]
fn a_broken_video_is_reported_not_retried_for_ever() {
    let Some(ff) = ffmpeg() else {
        eprintln!("skipped: no ffmpeg");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("відео");
    std::fs::create_dir_all(&src).unwrap();
    make(
        &ff,
        &src.join("good.mov"),
        &[
            "-c:v",
            "libx265",
            "-x265-params",
            "log-level=error",
            "-tag:v",
            "hvc1",
            "-c:a",
            "aac",
        ],
    );
    // the header is there, the picture is not (a copy cut off before the data)
    let bytes = std::fs::read(src.join("good.mov")).unwrap();
    let moov = bytes.windows(4).position(|w| w == b"moov").unwrap();
    let ftyp = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    let mut broken = bytes[..ftyp].to_vec();
    broken.extend_from_slice(&bytes[moov - 4..]);
    std::fs::write(src.join("broken.mov"), broken).unwrap();
    std::fs::remove_file(src.join("good.mov")).unwrap();

    let data = dir.path().join("дані");
    std::fs::create_dir_all(&data).unwrap();
    let db = data.join("skrynia.sqlite");
    let mut archive = Archive::create(&db).unwrap();
    archive.ensure_defaults(&data.join("Оригінали")).unwrap();
    let writer = Writer::start(archive);
    import_folder(&writer, &data, &src, |_| {}).unwrap();
    let reader = Archive::reader(&db).unwrap();
    playback::queue_all(&writer).unwrap();
    let stop = AtomicBool::new(false);
    let tools = Tools::with_ffmpeg(Some(ff));
    let c = playback::run_queue(&writer, &reader, &tools, &data, None, &stop, |_, _| {}).unwrap();
    assert_eq!(c.failed, 1, "{c:?}");
    let fid = fid_of(&reader, "broken.mov");
    let Serve::Failed(why) = playback::serve(&reader, &data, &fid).unwrap() else {
        panic!("not reported");
    };
    assert!(!why.is_empty());
    // the failed task is not taken again by the next run
    let c = playback::run_queue(&writer, &reader, &tools, &data, None, &stop, |_, _| {}).unwrap();
    assert_eq!(c, Counts::default());
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}
