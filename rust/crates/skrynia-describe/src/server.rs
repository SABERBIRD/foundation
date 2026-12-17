//! The model running: llama.cpp's `llama-server` from the setup step, started on this computer only
//! (127.0.0.1, a free port), in the background at a lower priority, and stopped when dropped.
//!
//! One picture goes in as a JPEG; the answer is the model's text. Where the model runs follows
//! [`crate::judge`]: on the card (every layer on the GPU), on the processor (none), or split (llama.cpp
//! decides how many layers fit). When the card fails to start the model, it starts once more on the
//! processor, so a description is slow rather than impossible.

use std::io::Read;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::{files, server_path, Model, Res};

/// How long loading a model may take before giving up (a big model from a slow disk).
const LOAD: Duration = Duration::from_secs(300);
/// One answer: a big model on the processor of a weak computer is slow.
const ANSWER: Duration = Duration::from_secs(900);
/// Room for one picture (a 768-pixel picture is about 600 tokens), the prompt and the answer.
const CONTEXT: u32 = 4096;

/// Where the model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Gpu,
    Mixed,
    Cpu,
}

impl Place {
    /// From [`crate::Verdict::place`].
    pub fn from_key(key: &str) -> Place {
        match key {
            "gpu" => Place::Gpu,
            "mixed" => Place::Mixed,
            _ => Place::Cpu,
        }
    }
}

/// The arguments `llama-server` gets.
pub fn args(model: &Path, mmproj: &Path, port: u16, place: Place, threads: usize) -> Vec<String> {
    let mut a = vec![
        "-m".to_string(),
        model.display().to_string(),
        "--mmproj".into(),
        mmproj.display().to_string(),
        "--host".into(),
        "127.0.0.1".into(),
        // passed always: the default port changed between versions
        "--port".into(),
        port.to_string(),
        "-c".into(),
        CONTEXT.to_string(),
        "-np".into(),
        "1".into(),
        "-t".into(),
        threads.max(1).to_string(),
    ];
    match place {
        Place::Gpu => a.extend(["-ngl".into(), "99".into()]),
        Place::Cpu => a.extend(["-ngl".into(), "0".into()]),
        // split: llama.cpp fits as many layers on the card as its memory takes
        Place::Mixed => {}
    }
    a
}

/// Threads for the model: the physical cores but one, so the computer stays usable.
pub fn threads(logical: usize) -> usize {
    (logical / 2).saturating_sub(1).max(1)
}

/// A running model.
pub struct Server {
    child: Child,
    port: u16,
    /// The catalog id of the model running.
    pub model: String,
    /// Where it runs in the end (the processor after the card failed).
    pub place: Place,
    agent: ureq::Agent,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> Res<u16> {
    let l = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("немає вільного порту: {e}"))?;
    Ok(l.local_addr().map_err(|e| e.to_string())?.port())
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

/// The last lines the server wrote, for the reason it stopped.
fn tail(log: &Path) -> String {
    let mut s = String::new();
    if let Ok(mut f) = std::fs::File::open(log) {
        let _ = f.read_to_string(&mut s);
    }
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join(" | ")
}

impl Server {
    /// Start `model` where `place` says; when the card fails, once more on the processor.
    pub fn start(data: &Path, model: &Model, place: Place, logical_threads: usize) -> Res<Server> {
        match Self::start_at(data, model, place, logical_threads) {
            Err(e) if place != Place::Cpu => {
                Self::start_at(data, model, Place::Cpu, logical_threads).map_err(|_| e)
            }
            r => r,
        }
    }

    fn start_at(data: &Path, model: &Model, place: Place, logical: usize) -> Res<Server> {
        let exe = server_path(data);
        if !exe.is_file() {
            return Err("програма для моделі опису не встановлена".into());
        }
        let f = files(data, model);
        let (m, mm): (&PathBuf, &PathBuf) = (&f[0].1, &f[1].1);
        if !m.is_file() || !mm.is_file() {
            return Err(format!("модель «{}» не встановлена", model.name));
        }
        let port = free_port()?;
        let log = model.folder(data).join("server.log");
        let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&exe);
        cmd.args(args(m, mm, port, place, threads(logical)))
            .current_dir(exe.parent().unwrap_or(data))
            .stdin(Stdio::null())
            .stdout(out.try_clone().map_err(|e| e.to_string())?)
            .stderr(out);
        background(&mut cmd);
        let child = cmd
            .spawn()
            .map_err(|e| format!("модель опису не запустилась: {e}"))?;
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(5))
            .timeout_read(ANSWER)
            .build();
        let mut s = Server {
            child,
            port,
            model: model.id.clone(),
            place,
            agent,
        };
        let started = Instant::now();
        loop {
            if let Ok(Some(status)) = s.child.try_wait() {
                return Err(format!(
                    "модель опису зупинилась під час завантаження ({status}): {}",
                    tail(&log)
                ));
            }
            let ok = s
                .agent
                .get(&s.url("/health"))
                .timeout(Duration::from_secs(2))
                .call()
                .is_ok();
            if ok {
                return Ok(s);
            }
            if started.elapsed() > LOAD {
                return Err("модель опису не завантажилась за 5 хвилин".into());
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// Ask about one picture: the system words, the request and the JPEG; the model's text.
    pub fn ask(&self, system: &str, prompt: &str, jpeg: &[u8]) -> Res<String> {
        let body = request(system, prompt, jpeg);
        let resp = self
            .agent
            .post(&self.url("/v1/chat/completions"))
            .set("Content-Type", "application/json")
            .send_string(&body.to_string())
            .map_err(|e| format!("модель опису не відповіла: {e}"))?;
        let text = resp.into_string().map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        v["choices"][0]["message"]["content"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| "модель опису дала порожню відповідь".into())
    }
}

/// The request: an OpenAI-style chat with the picture inline, answered as JSON with a title and a
/// description.
pub fn request(system: &str, prompt: &str, jpeg: &[u8]) -> Value {
    json!({
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": [
                {"type": "text", "text": prompt},
                {"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{}", base64(jpeg))}},
            ]},
        ],
        "temperature": 0.2,
        "max_tokens": 400,
        "repeat_penalty": 1.15,
        "response_format": {"type": "json_schema", "json_schema": {"schema": {
            "type": "object",
            "properties": {"title": {"type": "string"}, "description": {"type": "string"}},
            "required": ["title", "description"],
        }}},
    })
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn args_put_the_model_where_it_fits() {
        let a = args(
            Path::new("m.gguf"),
            Path::new("p.gguf"),
            4242,
            Place::Gpu,
            7,
        );
        let s = a.join(" ");
        assert!(s.contains("--port 4242") && s.contains("--host 127.0.0.1"));
        assert!(s.contains("-ngl 99") && s.contains("-t 7") && s.contains("--mmproj p.gguf"));
        assert!(args(Path::new("m"), Path::new("p"), 1, Place::Cpu, 1)
            .join(" ")
            .contains("-ngl 0"));
        assert!(!args(Path::new("m"), Path::new("p"), 1, Place::Mixed, 1)
            .join(" ")
            .contains("-ngl"));
        assert_eq!(threads(16), 7);
        assert_eq!(threads(2), 1);
    }

    #[test]
    fn the_request_carries_the_picture() {
        let r = request("sys", "опиши", b"abc");
        assert_eq!(
            r["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/jpeg;base64,YWJj"
        );
        assert_eq!(r["response_format"]["type"], "json_schema");
    }
}
