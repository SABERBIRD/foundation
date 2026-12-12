//! The sound of a recording or a video as plain samples: 16,000 a second, one channel, as speech models
//! want it. ffmpeg (only the one the setup step installed) decodes any format it knows (voice messages in
//! OGG/Opus, M4A, AMR, MP3, the sound track of a video) and sends the samples through a pipe, so nothing is
//! written to disk.

use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::frames::Error;
use crate::tools::Tools;

/// Samples a second.
pub const RATE: usize = 16_000;

/// The samples (−1…1) of the first sound track, or `None` when the file has no sound at all (a silent
/// video). `max_seconds` cuts very long recordings.
pub fn samples(
    tools: &Tools,
    path: &Path,
    max_seconds: Option<f64>,
    stop: &AtomicBool,
) -> Result<Option<Vec<f32>>, Error> {
    let mut cmd = tools.ffmpeg_command().ok_or(Error::NoTools)?;
    cmd.arg("-i").arg(path);
    if let Some(s) = max_seconds {
        cmd.args(["-t", &format!("{s:.3}")]);
    }
    cmd.args([
        "-map",
        "0:a:0?",
        "-vn",
        "-sn",
        "-dn",
        "-ac",
        "1",
        "-ar",
        &RATE.to_string(),
    ])
    .args(["-f", "f32le", "-"])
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
    let (mut bytes, mut chunk) = (Vec::new(), vec![0u8; 1 << 16]);
    let read = loop {
        if stop.load(Ordering::Relaxed) {
            break Err(Error::Stopped);
        }
        match stdout.read(&mut chunk) {
            Ok(0) => break Ok(()),
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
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
    // "-map 0:a:0?" maps nothing in a file without sound: ffmpeg then has no output stream
    let silent =
        errors.contains("does not contain any stream") || errors.contains("Output file is empty");
    if !ok {
        if silent {
            return Ok(None);
        }
        let reason = errors
            .lines()
            .rfind(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim();
        return Err(Error::Failed(if reason.is_empty() {
            "ffmpeg не зміг прочитати звук".into()
        } else {
            format!("ffmpeg: {reason}")
        }));
    }
    if bytes.is_empty() && silent {
        return Ok(None);
    }
    Ok(Some(
        bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect(),
    ))
}
