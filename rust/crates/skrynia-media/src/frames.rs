//! Still frames from a video, for the jobs that look at pictures (faces, text). ffmpeg decodes the video
//! (upright, as the player shows it) and sends the frames as BMP pictures through a pipe, so nothing is
//! written to disk. The frames are spread evenly over the video, at most one every few seconds and at most
//! a set number in all, so a long film costs no more than a short clip.

use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::tools::Tools;

/// How frames are taken.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sampling {
    /// Seconds between two frames at least.
    pub every: f64,
    /// Frames from one video at most.
    pub max_frames: usize,
    /// The longer side of a frame at most, in pixels (smaller frames are kept as they are).
    pub max_side: u32,
}

impl Default for Sampling {
    fn default() -> Self {
        Self {
            every: 2.0,
            max_frames: 40,
            max_side: 1280,
        }
    }
}

impl Sampling {
    /// Seconds between frames for a video of this length: spread over the whole video, never closer than
    /// [`Sampling::every`]. Without a known length, [`Sampling::every`].
    pub fn interval(&self, duration: Option<f64>) -> f64 {
        match duration {
            Some(d) if d.is_finite() && d > 0.0 => {
                (d / self.max_frames.max(1) as f64).max(self.every)
            }
            _ => self.every,
        }
    }
}

/// One frame: when it is shown (seconds from the start) and the picture as a BMP file.
#[derive(Debug, Clone)]
pub struct Frame {
    pub at: f64,
    pub bmp: Vec<u8>,
}

/// Why no frames came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// ffmpeg is not where the setup step puts it: the video waits.
    NoTools,
    /// Stopped by the user or the app.
    Stopped,
    /// ffmpeg could not read the video; the reason, for the user.
    Failed(String),
}

/// Split whole BMP files off the front of `buf`.
fn take_bmps(buf: &mut Vec<u8>, out: &mut Vec<Vec<u8>>) -> Result<(), Error> {
    loop {
        if buf.len() < 6 {
            return Ok(());
        }
        if &buf[..2] != b"BM" {
            return Err(Error::Failed("ffmpeg прислав не кадр".into()));
        }
        let size = u32::from_le_bytes([buf[2], buf[3], buf[4], buf[5]]) as usize;
        if size < 26 {
            return Err(Error::Failed("ffmpeg прислав зіпсований кадр".into()));
        }
        if buf.len() < size {
            return Ok(());
        }
        let rest = buf.split_off(size);
        out.push(std::mem::replace(buf, rest));
    }
}

/// Frames of the video at `path`, spread as `sampling` says. `duration` (seconds) comes from reading the
/// file; without it frames are taken every [`Sampling::every`] seconds from the start, up to the limit.
///
/// A long video (frames [`KEYFRAMES_FROM`] seconds apart or more) is first read from its key frames only,
/// which is many times faster; if that gives fewer than three quarters of the frames wanted (a video with few key
/// frames, such as a screen recording), every frame is decoded instead.
pub fn sample(
    tools: &Tools,
    path: &Path,
    duration: Option<f64>,
    sampling: &Sampling,
    stop: &AtomicBool,
) -> Result<Vec<Frame>, Error> {
    let every = sampling.interval(duration);
    if every >= KEYFRAMES_FROM {
        let wanted = duration.map_or(sampling.max_frames, |d| {
            ((d / every).floor() as usize + 1).min(sampling.max_frames)
        });
        let frames = run(tools, path, every, sampling, true, stop)?;
        if frames.len() * 4 >= wanted * 3 {
            return Ok(frames);
        }
    }
    run(tools, path, every, sampling, false, stop)
}

/// From this many seconds between frames, key frames are tried first.
pub const KEYFRAMES_FROM: f64 = 10.0;

fn run(
    tools: &Tools,
    path: &Path,
    every: f64,
    sampling: &Sampling,
    keyframes: bool,
    stop: &AtomicBool,
) -> Result<Vec<Frame>, Error> {
    let mut cmd = tools.ffmpeg_command().ok_or(Error::NoTools)?;
    let side = sampling.max_side.max(2);
    // the first frame, then each frame at least `every` seconds after the last one taken
    let filter = format!(
        "select='isnan(prev_selected_t)+gte(t-prev_selected_t\\,{every:.3})',scale=w='if(gte(iw,ih),min({side},iw),-2)':h='if(gte(iw,ih),-2,min({side},ih))',showinfo"
    );
    if keyframes {
        cmd.args(["-skip_frame", "nokey"]);
    }
    // showinfo tells when each frame is shown; it writes at the info level, so errors are told apart by
    // their level
    cmd.args(["-nostats", "-loglevel", "level+info"]);
    cmd.arg("-i")
        .arg(path)
        .args(["-an", "-sn", "-dn", "-vf", &filter])
        .args([
            "-fps_mode",
            "vfr",
            "-frames:v",
            &sampling.max_frames.max(1).to_string(),
        ])
        .args(["-f", "image2pipe", "-c:v", "bmp", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Failed(format!("не вдалося запустити ffmpeg: {e}")))?;
    let mut stderr = child.stderr.take().expect("piped");
    let errors = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let mut stdout = child.stdout.take().expect("piped");
    let (mut buf, mut bmps, mut chunk) = (Vec::new(), Vec::new(), vec![0u8; 1 << 16]);
    let read = loop {
        if stop.load(Ordering::Relaxed) {
            break Err(Error::Stopped);
        }
        match stdout.read(&mut chunk) {
            Ok(0) => break Ok(()),
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Err(e) = take_bmps(&mut buf, &mut bmps) {
                    break Err(e);
                }
            }
            Err(e) => break Err(Error::Failed(e.to_string())),
        }
    };
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait();
    let errors = errors.join().unwrap_or_default();
    read?;
    let ok = status.map(|s| s.success()).unwrap_or(false);
    let reason = errors
        .lines()
        .rfind(|l| l.contains("[error]") || l.contains("[fatal]"))
        .map(|l| l.rsplit("] ").next().unwrap_or(l).trim().to_string());
    if !ok || (bmps.is_empty() && reason.is_some()) {
        return Err(Error::Failed(match reason {
            Some(r) if !r.is_empty() => format!("ffmpeg: {r}"),
            _ => "ffmpeg не зміг прочитати відео".into(),
        }));
    }
    let times = shown_at(&errors);
    Ok(bmps
        .into_iter()
        .enumerate()
        .map(|(i, bmp)| Frame {
            at: times.get(i).copied().unwrap_or(i as f64 * every),
            bmp,
        })
        .collect())
}

/// When each frame passed through `showinfo` is shown, in seconds rounded to tenths, in order.
fn shown_at(log: &str) -> Vec<f64> {
    log.split("pts_time:")
        .skip(1)
        .filter_map(|rest| {
            let num: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                .collect();
            num.parse::<f64>().ok()
        })
        .map(|t| (t.max(0.0) * 10.0).round() / 10.0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spread_over_the_video() {
        let s = Sampling::default();
        assert_eq!(s.interval(None), 2.0);
        assert_eq!(s.interval(Some(10.0)), 2.0);
        assert_eq!(s.interval(Some(400.0)), 10.0);
        assert_eq!(s.interval(Some(f64::NAN)), 2.0);
    }

    #[test]
    fn times_from_showinfo() {
        let log = "[Parsed_showinfo_2 @ 0x1] [info] n:   0 pts:      0 pts_time:0 duration:1\n\
                   [info] Input #0\n[Parsed_showinfo_2 @ 0x1] [info] n:   1 pts:  15 pts_time:12.04 x";
        assert_eq!(shown_at(log), [0.0, 12.0]);
    }

    #[test]
    fn bmps_are_split_whole() {
        let one = |n: u8| {
            let mut b = b"BM".to_vec();
            b.extend_from_slice(&30u32.to_le_bytes());
            b.extend(std::iter::repeat_n(n, 24));
            b
        };
        let mut stream: Vec<u8> = [one(1), one(2)].concat();
        stream.extend_from_slice(&one(3)[..10]);
        let mut out = Vec::new();
        take_bmps(&mut stream, &mut out).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[1][29], 2);
        assert_eq!(stream.len(), 10);
        let mut bad = b"XX123456".to_vec();
        assert!(take_bmps(&mut bad, &mut out).is_err());
    }
}
