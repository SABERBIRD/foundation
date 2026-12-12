//! Still frames taken from videos by a real ffmpeg (found on PATH, for the test only). Skipped without
//! ffmpeg, unless SKRYNIA_REQUIRE_FFMPEG=1.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use skrynia_media::frames::{sample, Error, Sampling};
use skrynia_media::tools::Tools;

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

fn run(ffmpeg: &Path, args: &[&str]) {
    let status = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "{args:?}");
}

fn size(bmp: &[u8]) -> (usize, usize) {
    let p = skrynia_parse::decode::open(bmp).unwrap();
    (p.rgb.width, p.rgb.height)
}

#[test]
fn frames_are_spread_upright_and_small_enough() {
    let Some(ff) = ffmpeg() else {
        eprintln!("ffmpeg not found: skipped");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let video = dir.path().join("кліп.mp4");
    let s = video.to_str().unwrap();
    run(
        &ff,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=25:duration=9",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            s,
        ],
    );
    let tools = Tools::with_ffmpeg(Some(ff.clone()));
    let stop = AtomicBool::new(false);

    let frames = sample(&tools, &video, Some(9.0), &Sampling::default(), &stop).unwrap();
    let at: Vec<f64> = frames.iter().map(|f| f.at).collect();
    assert_eq!(at, [0.0, 2.0, 4.0, 6.0, 8.0]);
    assert_eq!(size(&frames[0].bmp), (640, 360));
    // the picture moves: frames differ
    assert_ne!(frames[0].bmp, frames[1].bmp);

    let few = Sampling {
        max_frames: 3,
        max_side: 320,
        ..Sampling::default()
    };
    let frames = sample(&tools, &video, Some(9.0), &few, &stop).unwrap();
    assert_eq!(
        frames.iter().map(|f| f.at).collect::<Vec<_>>(),
        [0.0, 3.0, 6.0]
    );
    assert_eq!(size(&frames[2].bmp), (320, 180));

    // a phone video held upright: the frames are upright, as the player shows them
    let turned = dir.path().join("телефон.mp4");
    run(
        &ff,
        &[
            "-display_rotation:v",
            "90",
            "-i",
            s,
            "-c",
            "copy",
            turned.to_str().unwrap(),
        ],
    );
    let frames = sample(&tools, &turned, Some(9.0), &few, &stop).unwrap();
    assert_eq!(size(&frames[0].bmp), (180, 320));

    // a long video is read from its key frames; with too few of them, from every frame
    let rare = Sampling {
        every: 10.0,
        max_frames: 40,
        max_side: 320,
    };
    let keyed = dir.path().join("ключові.mp4");
    run(
        &ff,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=5:duration=31",
            "-c:v",
            "libx264",
            "-g",
            "50",
            "-pix_fmt",
            "yuv420p",
            keyed.to_str().unwrap(),
        ],
    );
    let at = |v: &[skrynia_media::frames::Frame]| v.iter().map(|f| f.at).collect::<Vec<_>>();
    assert_eq!(
        at(&sample(&tools, &keyed, Some(31.0), &rare, &stop).unwrap()),
        [0.0, 10.0, 20.0, 30.0]
    );
    // key frames every 7 seconds: the frames are where the key frames are, and say so
    let seven = dir.path().join("сім.mp4");
    run(
        &ff,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=5:duration=31",
            "-c:v",
            "libx264",
            "-g",
            "35",
            "-sc_threshold",
            "0",
            "-pix_fmt",
            "yuv420p",
            seven.to_str().unwrap(),
        ],
    );
    assert_eq!(
        at(&sample(&tools, &seven, Some(31.0), &rare, &stop).unwrap()),
        [0.0, 14.0, 28.0]
    );
    let sparse = dir.path().join("мало-ключових.mp4");
    run(
        &ff,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=5:duration=31",
            "-c:v",
            "libx264",
            "-g",
            "1000",
            "-sc_threshold",
            "0",
            "-pix_fmt",
            "yuv420p",
            sparse.to_str().unwrap(),
        ],
    );
    assert_eq!(
        at(&sample(&tools, &sparse, Some(31.0), &rare, &stop).unwrap()),
        [0.0, 10.0, 20.0, 30.0]
    );

    // shorter than one interval: still one frame
    let short = dir.path().join("мить.mp4");
    run(
        &ff,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=25:duration=0.5",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            short.to_str().unwrap(),
        ],
    );
    assert_eq!(
        sample(&tools, &short, Some(0.5), &few, &stop)
            .unwrap()
            .len(),
        1
    );

    // not a video, no ffmpeg, stopped
    let broken = dir.path().join("зламане.mp4");
    std::fs::write(&broken, b"not a video at all").unwrap();
    assert!(matches!(
        sample(&tools, &broken, None, &few, &stop),
        Err(Error::Failed(_))
    ));
    assert_eq!(
        sample(&Tools::default(), &video, None, &few, &stop).unwrap_err(),
        Error::NoTools
    );
    let stopped = AtomicBool::new(true);
    assert_eq!(
        sample(&tools, &video, None, &few, &stopped).unwrap_err(),
        Error::Stopped
    );
}

#[test]
fn sound_comes_as_16_khz_mono_and_a_silent_video_has_none() {
    let Some(ff) = ffmpeg() else {
        eprintln!("ffmpeg not found: skipped");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let voice = dir.path().join("голосове.ogg");
    run(
        &ff,
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=2",
            "-ac",
            "2",
            "-c:a",
            "libopus",
            voice.to_str().unwrap(),
        ],
    );
    let clip = dir.path().join("кліп.mp4");
    run(
        &ff,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=10:duration=3",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=300:duration=3",
            "-shortest",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            clip.to_str().unwrap(),
        ],
    );
    let silent = dir.path().join("тиша.mp4");
    run(
        &ff,
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=10:duration=2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            silent.to_str().unwrap(),
        ],
    );
    let tools = Tools::with_ffmpeg(Some(ff));
    let stop = AtomicBool::new(false);
    use skrynia_media::audio::{samples, RATE};

    let s = samples(&tools, &voice, None, &stop).unwrap().unwrap();
    assert!(
        (s.len() as f64 / RATE as f64 - 2.0).abs() < 0.1,
        "{}",
        s.len()
    );
    let loud = s.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
    // the test tone is at an eighth of full loudness
    assert!(loud > 0.1 && loud <= 1.01, "{loud}");
    // 440 Hz: about 880 sign changes a second
    let crossings = s
        .windows(2)
        .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
        .count();
    assert!((crossings as f64 / 2.0 - 880.0).abs() < 30.0, "{crossings}");

    let s = samples(&tools, &clip, Some(1.5), &stop).unwrap().unwrap();
    assert!(
        (s.len() as f64 / RATE as f64 - 1.5).abs() < 0.1,
        "{}",
        s.len()
    );
    assert_eq!(samples(&tools, &silent, None, &stop).unwrap(), None);

    let broken = dir.path().join("зламане.ogg");
    std::fs::write(&broken, b"not sound").unwrap();
    assert!(matches!(
        samples(&tools, &broken, None, &stop),
        Err(Error::Failed(_))
    ));
    assert_eq!(
        samples(&Tools::default(), &voice, None, &stop).unwrap_err(),
        Error::NoTools
    );
}
