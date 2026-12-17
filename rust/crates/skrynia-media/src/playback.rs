//! What the interface plays for a video, and the playback copies made in the background.
//!
//! Queue kind `playback`; result step `playback`, one per file:
//!
//! ```json
//! {"action": "original" | "remux" | "transcode", "video": ["hvc1"], "audio": ["mp4a"],
//!  "mime": "video/mp4", "copy": "кеш/відео/ab/<file id>.mp4", "encoder": "libx264", "seconds": 12.4}
//! ```
//!
//! `copy` (relative to the data folder) and `encoder` are there only when a copy was made. A failed copy is
//! kept as a result with status `error` and the reason in `error`, so the interface can say why a video
//! does not play instead of waiting for ever.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use skrynia_import::import;
use skrynia_import::media::{self, Codecs};
use skrynia_store::queue::{self, ResultMeta, Task};
use skrynia_store::{Pending, Priority, Result, Writer};

use crate::tools::Tools;

/// The queue kind and result step.
pub const KIND: &str = "playback";
/// Copies wait behind reading (10) and recognition jobs: a video the user opens is moved to the front
/// ([`hurry`]).
pub const PRIORITY: i64 = 60;
/// The longer side of a re-encoded copy; larger videos are scaled down (the copy is for watching in the
/// archive, the original stays as it is).
pub const MAX_SIDE: u32 = 1920;
/// Bump when the copies change, so that they are made again.
pub const VERSION: i64 = 1;

/// What a video needs before the web view can play it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Plays as it is, served with this content type.
    Original { mime: &'static str },
    /// The video track plays; only the sound (or the container) needs changing: a fast copy that keeps
    /// the picture bit for bit.
    Remux,
    /// The picture has to be re-encoded to H.264.
    Transcode,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::Original { .. } => "original",
            Action::Remux => "remux",
            Action::Transcode => "transcode",
        }
    }
}

fn h264(v: &str) -> bool {
    matches!(v, "avc1" | "avc3")
}

fn aac_or_mp3(a: &str) -> bool {
    matches!(a, "mp4a" | ".mp3")
}

/// What a file of this type (`files.sniffed`) with these tracks needs; `None` when it is not a video.
pub fn decide(sniffed: &str, codecs: Option<&Codecs>) -> Option<Action> {
    match sniffed {
        "mp4" | "mov" | "3gp" => Some(match codecs {
            Some(c) if c.video.is_empty() && c.audio.is_empty() => Action::Transcode,
            Some(c) if c.video.iter().all(|v| h264(v)) => {
                if c.audio.iter().all(|a| aac_or_mp3(a)) {
                    Action::Original { mime: "video/mp4" }
                } else {
                    Action::Remux
                }
            }
            // HEVC, ProRes, H.263, MJPEG …, or a container the atoms reader could not follow
            _ => Action::Transcode,
        }),
        // VP8/VP9/AV1 with Vorbis/Opus: the web view plays WebM itself
        "webm" => Some(Action::Original { mime: "video/webm" }),
        "mkv" | "avi" => Some(Action::Transcode),
        _ => None,
    }
}

/// Where the copy of a file lives, relative to the data folder.
pub fn copy_rel(fid: &str) -> String {
    format!("кеш/відео/{}/{fid}.mp4", fid.get(..2).unwrap_or(fid))
}

struct VideoFile {
    sniffed: String,
    path: Option<PathBuf>,
}

fn video_file(con: &Connection, fid: &str) -> Result<Option<VideoFile>> {
    let row: Option<(String, String)> = con
        .query_row(
            "SELECT coalesce(kind,''), coalesce(sniffed,'') FROM files WHERE id=?",
            [fid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((kind, sniffed)) = row else {
        return Ok(None);
    };
    if kind != "video" {
        return Ok(None);
    }
    Ok(Some(VideoFile {
        sniffed,
        path: import::file_path(con, fid)?,
    }))
}

fn last_result(con: &Connection, fid: &str) -> Result<Option<(String, Value)>> {
    let row: Option<(String, String)> = con
        .query_row(
            "SELECT status, data FROM results WHERE file_id=? AND step=? ORDER BY created_at DESC LIMIT 1",
            params![fid, KIND],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        Some((status, data)) => Some((status, serde_json::from_str(&data)?)),
        None => None,
    })
}

/// What the interface should do with a video right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Serve {
    /// Play this file with this content type.
    Play { path: PathBuf, mime: &'static str },
    /// A copy is needed and not made yet: show the poster and «готую відео до перегляду»; call [`hurry`].
    Waiting,
    /// The copy could not be made; the reason, for the user.
    Failed(String),
    /// Not a video (or not in the archive).
    NotVideo,
}

/// What to play for a file, from what the archive knows (fast: reads the container's atoms at most).
pub fn serve(reader: &Connection, data: &Path, fid: &str) -> Result<Serve> {
    let Some(file) = video_file(reader, fid)? else {
        return Ok(Serve::NotVideo);
    };
    let Some(path) = file.path else {
        return Ok(Serve::NotVideo);
    };
    if let Some((status, res)) = last_result(reader, fid)? {
        if status == "error" {
            let why = res["error"].as_str().unwrap_or("невідома помилка");
            return Ok(Serve::Failed(why.to_string()));
        }
        if let Some(rel) = res["copy"].as_str() {
            let copy = data.join(rel);
            return Ok(if copy.is_file() {
                Serve::Play {
                    path: copy,
                    mime: "video/mp4",
                }
            } else {
                // the cache was cleared: the copy is made again
                Serve::Waiting
            });
        }
    }
    let codecs = media::codecs(&path);
    Ok(match decide(&file.sniffed, codecs.as_ref()) {
        Some(Action::Original { mime }) => Serve::Play { path, mime },
        Some(_) => Serve::Waiting,
        None => Serve::NotVideo,
    })
}

/// The user opened this video: its copy goes to the front of the queue (a user write, never held up by
/// the background).
pub fn hurry(writer: &Writer, fid: &str) -> Pending<()> {
    let fid = fid.to_string();
    writer.submit(Priority::User, move |con| {
        queue::enqueue(con, KIND, &fid, None, 0)
    })
}

/// Queue a copy for every video that has no playback result yet (after the setup step installed ffmpeg,
/// or for an archive the Python app filled). Returns how many were queued.
pub fn queue_all(writer: &Writer) -> Result<usize> {
    writer
        .submit(Priority::Background, |con| {
            let ids: Vec<String> = {
                let mut st = con.prepare(
                    "SELECT id FROM files WHERE kind='video' AND NOT EXISTS
                     (SELECT 1 FROM results r WHERE r.file_id=files.id AND r.step=?)",
                )?;
                let rows = st
                    .query_map([KIND], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                rows
            };
            for id in &ids {
                queue::enqueue(con, KIND, id, None, PRIORITY)?;
            }
            Ok(ids.len())
        })
        .wait()
}

/// What a run of the queue did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// Play as they are; nothing was made.
    pub original: usize,
    /// Copies made.
    pub copied: usize,
    /// Copies that failed (kept as an error result).
    pub failed: usize,
    /// Need ffmpeg, which the setup step has not installed: left in the queue.
    pub waiting_for_setup: usize,
}

enum Outcome {
    Done(Value, &'static str),
    Failed(Value),
    Stopped,
}

fn elapsed(t: Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 10.0).round() / 10.0
}

/// The arguments for ffmpeg after `-i <input>`, for one encoder.
fn encode_args(action: Action, encoder: &str) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "0:a:0?".into(),
        "-sn".into(),
        "-dn".into(),
    ];
    match action {
        Action::Remux => a.extend(["-c:v".into(), "copy".into()]),
        _ => {
            let pix = if encoder == "h264_qsv" {
                "nv12"
            } else {
                "yuv420p"
            };
            // fit in MAX_SIDE × MAX_SIDE without ever enlarging, with even sides
            let s = format!("min(1\\,{MAX_SIDE}/max(iw\\,ih))");
            a.extend([
                "-vf".into(),
                format!("scale=w='trunc(iw*{s}/2)*2':h='trunc(ih*{s}/2)*2',format={pix}"),
                "-c:v".into(),
                encoder.into(),
            ]);
            let quality: &[&str] = match encoder {
                "libx264" => &["-preset", "veryfast", "-crf", "22"],
                "h264_nvenc" => &["-preset", "p4", "-rc", "vbr", "-cq", "23", "-b:v", "0"],
                "h264_qsv" => &["-global_quality", "23"],
                "h264_amf" => &["-rc", "cqp", "-qp_i", "22", "-qp_p", "24"],
                _ => &["-b:v", "6M"],
            };
            a.extend(quality.iter().map(|s| s.to_string()));
        }
    }
    a.extend(
        [
            "-c:a",
            "aac",
            "-b:a",
            "160k",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    a
}

/// The H.264 encoders to try, best first: the graphics card's own (fast, leaves the processor free), then
/// software. One that fails once is not tried again in this run.
const ENCODERS: [&str; 6] = [
    "h264_nvenc",
    "h264_amf",
    "h264_qsv",
    "libx264",
    "h264_mf",
    "libopenh264",
];

/// Run ffmpeg once; `Ok(true)` when it finished well, `Ok(false)` when it failed (the reason in `log`),
/// `Err(())` when it was stopped.
fn run_ffmpeg(
    tools: &Tools,
    input: &Path,
    out: &Path,
    args: &[String],
    log: &Path,
    stop: &AtomicBool,
) -> std::result::Result<bool, ()> {
    let Some(mut cmd) = tools.ffmpeg_command() else {
        return Ok(false);
    };
    let threads = std::thread::available_parallelism()
        .map(|n| (n.get() / 2).max(1))
        .unwrap_or(1);
    cmd.arg("-y")
        .arg("-i")
        .arg(input)
        .args(args)
        .args(["-threads", &threads.to_string()])
        .arg(out)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    match fs::File::create(log) {
        Ok(f) => {
            cmd.stderr(f);
        }
        Err(_) => {
            cmd.stderr(Stdio::null());
        }
    }
    let Ok(mut child) = cmd.spawn() else {
        let _ = fs::write(log, "ffmpeg не запустився");
        return Ok(false);
    };
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(());
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return Ok(false),
        }
    }
}

fn tail(log: &Path) -> String {
    let text = fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(3);
    let mut s = lines[start..].join(" | ");
    if s.chars().count() > 400 {
        s = s.chars().take(400).collect();
    }
    if s.is_empty() {
        "ffmpeg завершився з помилкою".into()
    } else {
        s
    }
}

fn make_copy(
    tools: &Tools,
    data: &Path,
    fid: &str,
    input: &Path,
    action: Action,
    failed_encoders: &mut Vec<String>,
    stop: &AtomicBool,
) -> Outcome {
    let started = Instant::now();
    let rel = copy_rel(fid);
    let out = data.join(&rel);
    let dir = out.parent().unwrap_or(data).to_path_buf();
    if let Err(e) = fs::create_dir_all(&dir) {
        return Outcome::Failed(json!(format!("кеш недоступний: {e}")));
    }
    let part = dir.join(format!("{fid}.part.mp4"));
    let log = dir.join(format!("{fid}.log"));
    let encoders: Vec<&str> = match action {
        Action::Remux => vec!["copy"],
        _ => {
            let have = tools.encoders();
            ENCODERS
                .iter()
                .copied()
                .filter(|e| have.iter().any(|h| h == e))
                .filter(|e| !failed_encoders.iter().any(|f| f == e))
                .collect()
        }
    };
    if encoders.is_empty() {
        return Outcome::Failed(json!("у ffmpeg немає кодувальника H.264"));
    }
    let mut why = String::new();
    for enc in encoders {
        let args = encode_args(action, enc);
        match run_ffmpeg(tools, input, &part, &args, &log, stop) {
            Err(()) => {
                let _ = fs::remove_file(&part);
                let _ = fs::remove_file(&log);
                return Outcome::Stopped;
            }
            Ok(true) if media::codecs(&part).is_none_or(|c| c.video.is_empty()) => {
                // ffmpeg can finish "well" with nothing written when the source has no readable frames
                why = "у відео немає кадрів, які можна прочитати".into();
                let _ = fs::remove_file(&part);
                break;
            }
            Ok(true) => {
                let _ = fs::remove_file(&log);
                if let Err(e) = fs::rename(&part, &out) {
                    let _ = fs::remove_file(&part);
                    return Outcome::Failed(json!(format!("не вдалося зберегти копію: {e}")));
                }
                let size = fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
                return Outcome::Done(
                    json!({"copy": rel, "encoder": enc, "size": size, "seconds": elapsed(started)}),
                    enc,
                );
            }
            Ok(false) => {
                why = tail(&log);
                let _ = fs::remove_file(&part);
                if action != Action::Remux {
                    failed_encoders.push(enc.to_string());
                }
            }
        }
    }
    let _ = fs::remove_file(&log);
    Outcome::Failed(json!(why))
}

/// Make the playback copies in the queue, one video at a time, until the queue is empty, `limit` videos are
/// done or `stop` is set (a copy in progress is then dropped and its task goes back to the queue). Videos
/// that need ffmpeg while it is not installed stay in the queue.
pub fn run_queue(
    writer: &Writer,
    reader: &Connection,
    tools: &Tools,
    data: &Path,
    limit: Option<usize>,
    stop: &AtomicBool,
    mut progress: impl FnMut(usize, &str),
) -> Result<Counts> {
    let mut counts = Counts::default();
    let mut n = 0;
    let mut failed_encoders = Vec::new();
    writer
        .submit(Priority::Background, queue::requeue_stale)
        .wait()?;
    // tasks left waiting for ffmpeg are not taken again in this run
    let mut skipped: Vec<i64> = Vec::new();
    loop {
        let next = queue::queued(reader, KIND)?
            .into_iter()
            .find(|t| !skipped.contains(&t.id));
        let Some(Task { id, file_id }) = next else {
            break;
        };
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if !writer
            .submit(Priority::Background, move |con| queue::start(con, id))
            .wait()?
        {
            skipped.push(id);
            continue;
        }
        let file = video_file(reader, &file_id)?;
        let action = file.as_ref().and_then(|f| {
            let codecs = f.path.as_deref().and_then(media::codecs);
            decide(&f.sniffed, codecs.as_ref()).map(|a| (a, codecs))
        });
        let (input, (action, codecs)) = match (file.and_then(|f| f.path), action) {
            (Some(p), Some(a)) if p.is_file() => (p, a),
            _ => {
                // not a video, or the file is not on disk: nothing to make
                writer
                    .submit(Priority::Background, move |con| queue::finish(con, id))
                    .wait()?;
                continue;
            }
        };
        let tracks = codecs.unwrap_or_default();
        let mut res =
            json!({"action": action.name(), "video": tracks.video, "audio": tracks.audio});
        let outcome = match action {
            Action::Original { mime } => {
                res["mime"] = json!(mime);
                Outcome::Done(res.clone(), "atoms")
            }
            _ if tools.ffmpeg.is_none() => {
                counts.waiting_for_setup += 1;
                skipped.push(id);
                writer
                    .submit(Priority::Background, move |con| queue::release(con, id))
                    .wait()?;
                continue;
            }
            _ => match make_copy(
                tools,
                data,
                &file_id,
                &input,
                action,
                &mut failed_encoders,
                stop,
            ) {
                Outcome::Done(made, enc) => {
                    res["mime"] = json!("video/mp4");
                    for (k, v) in made.as_object().into_iter().flatten() {
                        res[k] = v.clone();
                    }
                    Outcome::Done(res.clone(), enc)
                }
                other => other,
            },
        };
        let fid = file_id.clone();
        match outcome {
            Outcome::Stopped => {
                writer
                    .submit(Priority::Background, move |con| queue::release(con, id))
                    .wait()?;
                break;
            }
            Outcome::Done(data, model) => {
                if matches!(action, Action::Original { .. }) {
                    counts.original += 1;
                } else {
                    counts.copied += 1;
                }
                let model = if model == "atoms" { "atoms" } else { "ffmpeg" };
                writer
                    .submit(Priority::Background, move |con| {
                        queue::save_result(
                            con,
                            &fid,
                            KIND,
                            model,
                            &data,
                            &ResultMeta {
                                version: VERSION,
                                ..Default::default()
                            },
                        )?;
                        queue::finish(con, id)
                    })
                    .wait()?;
            }
            Outcome::Failed(why) => {
                counts.failed += 1;
                res["error"] = why.clone();
                let msg = why.as_str().unwrap_or_default().to_string();
                writer
                    .submit(Priority::Background, move |con| {
                        queue::save_result(
                            con,
                            &fid,
                            KIND,
                            "ffmpeg",
                            &res,
                            &ResultMeta {
                                version: VERSION,
                                status: "error",
                                params: None,
                            },
                        )?;
                        queue::fail(con, id, &msg)
                    })
                    .wait()?;
            }
        }
        n += 1;
        progress(n, &file_id);
        if limit.is_some_and(|l| n >= l) {
            break;
        }
    }
    Ok(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(video: &[&str], audio: &[&str]) -> Codecs {
        Codecs {
            video: video.iter().map(|s| s.to_string()).collect(),
            audio: audio.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn decides_what_each_video_needs() {
        let mp4 = Action::Original { mime: "video/mp4" };
        assert_eq!(decide("mov", Some(&c(&["avc1"], &["mp4a"]))), Some(mp4));
        assert_eq!(decide("mp4", Some(&c(&["avc1"], &[]))), Some(mp4));
        assert_eq!(
            decide("mov", Some(&c(&["avc1"], &["lpcm"]))),
            Some(Action::Remux)
        );
        assert_eq!(
            decide("mov", Some(&c(&["hvc1"], &["mp4a"]))),
            Some(Action::Transcode)
        );
        assert_eq!(
            decide("mov", Some(&c(&["apcn"], &["sowt"]))),
            Some(Action::Transcode)
        );
        assert_eq!(
            decide("3gp", Some(&c(&["s263"], &["samr"]))),
            Some(Action::Transcode)
        );
        assert_eq!(decide("mov", None), Some(Action::Transcode));
        assert_eq!(
            decide("webm", None),
            Some(Action::Original { mime: "video/webm" })
        );
        assert_eq!(decide("avi", None), Some(Action::Transcode));
        assert_eq!(decide("jpeg", None), None);
    }

    #[test]
    fn copies_never_enlarge_and_keep_sides_even() {
        let a = encode_args(Action::Transcode, "libx264").join(" ");
        assert!(a.contains("scale=w='trunc(iw*min(1\\,1920/max(iw\\,ih))/2)*2'"));
        assert!(a.contains("-crf 22"));
        let r = encode_args(Action::Remux, "copy").join(" ");
        assert!(r.contains("-c:v copy") && r.contains("-c:a aac") && !r.contains("scale"));
    }
}
