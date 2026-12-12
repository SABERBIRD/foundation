//! The outside programs Скриня uses, found where the explicit setup step puts them. Nothing here downloads
//! anything or looks for programs elsewhere on the computer: a tool that is not in its place is missing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The folder the setup step fills: `<data>/інструменти`.
pub fn tools_dir(data: &Path) -> PathBuf {
    data.join("інструменти")
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// The outside programs, where they are.
#[derive(Debug, Default)]
pub struct Tools {
    pub ffmpeg: Option<PathBuf>,
    encoders: OnceLock<Vec<String>>,
}

impl Clone for Tools {
    fn clone(&self) -> Self {
        Self::with_ffmpeg(self.ffmpeg.clone())
    }
}

impl Tools {
    /// The tools the setup step has placed in `<data>/інструменти`.
    pub fn locate(data: &Path) -> Self {
        let ffmpeg = tools_dir(data).join(exe("ffmpeg"));
        Self::with_ffmpeg(ffmpeg.is_file().then_some(ffmpeg))
    }

    /// Tools at a given place (for tests and for a developer's own build).
    pub fn with_ffmpeg(ffmpeg: Option<PathBuf>) -> Self {
        Self {
            ffmpeg,
            encoders: OnceLock::new(),
        }
    }

    /// A command for ffmpeg that runs quietly and in the background: no window on Windows, below the
    /// normal priority, never reading the keyboard.
    pub fn ffmpeg_command(&self) -> Option<Command> {
        let mut cmd = Command::new(self.ffmpeg.as_ref()?);
        cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
        background(&mut cmd);
        Some(cmd)
    }

    /// The video encoders this ffmpeg has (asked once).
    pub fn encoders(&self) -> &[String] {
        self.encoders.get_or_init(|| {
            let Some(mut cmd) = self.ffmpeg_command() else {
                return Vec::new();
            };
            let Ok(out) = cmd.arg("-encoders").output() else {
                return Vec::new();
            };
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .filter_map(|l| {
                    let mut parts = l.split_whitespace();
                    let flags = parts.next()?;
                    let name = parts.next()?;
                    (flags.starts_with('V') && flags.len() == 6).then(|| name.to_string())
                })
                .collect()
        })
    }
}

#[cfg(windows)]
fn background(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
}

#[cfg(not(windows))]
fn background(_cmd: &mut Command) {}
