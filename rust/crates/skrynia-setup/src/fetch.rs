//! Installing at one press: the files each part needs, fetched from where their makers publish them,
//! unpacked and put in place in the data folder.
//!
//! Nothing here runs on its own: only the user's «Встановити» starts it (the explicit setup step). A part
//! this computer cannot take (no build for its system) has no plan, and the window says it is not
//! available here.

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{json, Value};
use skrynia_faces::onnx as faces;
use skrynia_media::tools::tools_dir;
use skrynia_ocr::onnx as ocr;
use skrynia_speech::{onnx as speech, voices};

use crate::Res;

/// The ONNX Runtime release the model loaders are built for (`ort` 2.0.0-rc.10).
pub const RUNTIME_VERSION: &str = "1.22.0";

/// How a downloaded file is packed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pack {
    /// The file itself.
    File,
    Zip,
    TarGz,
    TarXz,
}

/// One download.
#[derive(Debug, Clone)]
pub struct Fetch {
    pub url: String,
    pub pack: Pack,
    /// For a packed download: which members to take, each with where it goes. A member is named by the
    /// end of its path (`bin/ffmpeg.exe`), or by a folder and an extension (`bin/*.dll`, which goes into
    /// the folder given under its own name).
    pub take: Vec<(String, PathBuf)>,
    /// For a plain file: where it goes.
    pub to: Option<PathBuf>,
    /// About how much is downloaded, MB.
    pub mb: u64,
    /// A file some models have and others do not (a weights file beside the model): a missing one is
    /// skipped.
    pub optional: bool,
}

impl Fetch {
    fn file(url: impl Into<String>, to: PathBuf, mb: u64) -> Self {
        Self {
            url: url.into(),
            pack: Pack::File,
            take: Vec::new(),
            to: Some(to),
            mb,
            optional: false,
        }
    }

    fn packed(url: impl Into<String>, pack: Pack, take: Vec<(&str, PathBuf)>, mb: u64) -> Self {
        Self {
            url: url.into(),
            pack,
            take: take.into_iter().map(|(m, p)| (m.to_string(), p)).collect(),
            to: None,
            mb,
            optional: false,
        }
    }
}

/// What installing one part takes.
#[derive(Debug, Clone)]
pub struct Plan {
    pub files: Vec<Fetch>,
    /// The part's own description file, written last (`model.json`).
    pub then: Option<(PathBuf, Value)>,
    /// The name the part is installed under.
    pub name: String,
}

impl Plan {
    pub fn mb(&self) -> u64 {
        self.files.iter().filter(|f| !f.optional).map(|f| f.mb).sum()
    }
}

const HF: &str = "https://huggingface.co";
const GH: &str = "https://github.com";

fn win64() -> bool {
    cfg!(all(windows, target_arch = "x86_64"))
}

fn linux64() -> bool {
    cfg!(all(target_os = "linux", target_arch = "x86_64"))
}

fn mac() -> bool {
    cfg!(target_os = "macos")
}

/// The Whisper sizes there are, with their download size in full precision and in int8, MB.
const WHISPER: &[(&str, u64, u64)] = &[
    ("whisper-tiny", 150, 45),
    ("whisper-base", 290, 80),
    ("whisper-small", 970, 250),
    ("whisper-medium", 3060, 780),
    ("whisper-large-v3-turbo", 3240, 840),
];

/// The plan for one part (`ffmpeg`, `onnxruntime`, `ocr`, `faces`, `speech`, `voice`), or `None` when
/// this computer cannot take it. `model` and `variant` choose the speech model's size and precision
/// (`full` or `int8`); without them the small model in int8 is taken.
pub fn plan(data: &Path, key: &str, model: Option<&str>, variant: Option<&str>) -> Option<Plan> {
    let tools = tools_dir(data);
    match key {
        "ffmpeg" => {
            let base = format!("{GH}/BtbN/FFmpeg-Builds/releases/download/latest");
            let f = if win64() {
                Fetch::packed(
                    format!("{base}/ffmpeg-master-latest-win64-gpl-shared.zip"),
                    Pack::Zip,
                    vec![("bin/ffmpeg.exe", tools.join("ffmpeg.exe")), ("bin/*.dll", tools.clone())],
                    88,
                )
            } else if linux64() {
                Fetch::packed(
                    format!("{base}/ffmpeg-master-latest-linux64-gpl.tar.xz"),
                    Pack::TarXz,
                    vec![("bin/ffmpeg", tools.join("ffmpeg"))],
                    61,
                )
            } else {
                return None;
            };
            Some(Plan { files: vec![f], then: None, name: "ffmpeg".into() })
        }
        "onnxruntime" => {
            let to = ocr::runtime_path(data);
            let v = RUNTIME_VERSION;
            let files = if win64() {
                vec![
                    Fetch::packed(
                        format!("https://www.nuget.org/api/v2/package/Microsoft.ML.OnnxRuntime.DirectML/{v}"),
                        Pack::Zip,
                        vec![("runtimes/win-x64/native/onnxruntime.dll", to)],
                        60,
                    ),
                    Fetch::packed(
                        "https://www.nuget.org/api/v2/package/Microsoft.AI.DirectML/1.15.4",
                        Pack::Zip,
                        vec![("bin/x64-win/DirectML.dll", tools.join("DirectML.dll"))],
                        80,
                    ),
                ]
            } else if linux64() {
                vec![Fetch::packed(
                    format!("{GH}/microsoft/onnxruntime/releases/download/v{v}/onnxruntime-linux-x64-{v}.tgz"),
                    Pack::TarGz,
                    vec![(&format!("lib/libonnxruntime.so.{v}") as &str, to)],
                    7,
                )]
            } else if mac() {
                vec![Fetch::packed(
                    format!("{GH}/microsoft/onnxruntime/releases/download/v{v}/onnxruntime-osx-universal2-{v}.tgz"),
                    Pack::TarGz,
                    vec![(&format!("lib/libonnxruntime.{v}.dylib") as &str, to)],
                    52,
                )]
            } else {
                return None;
            };
            Some(Plan { files, then: None, name: format!("ONNX Runtime {v}") })
        }
        "ocr" => {
            let dir = ocr::models_dir(data);
            let base = format!("{HF}/monkt/paddleocr-onnx/resolve/main");
            let name = "pp-ocrv5-eslav".to_string();
            Some(Plan {
                files: vec![
                    Fetch::file(format!("{base}/detection/v5/det.onnx"), dir.join("det.onnx"), 84),
                    Fetch::file(format!("{base}/languages/eslav/rec.onnx"), dir.join("rec.onnx"), 8),
                    Fetch::file(format!("{base}/languages/eslav/dict.txt"), dir.join("dict.txt"), 1),
                ],
                then: Some((dir.join("model.json"), json!({ "name": name }))),
                name,
            })
        }
        "faces" => {
            let dir = faces::models_dir(data);
            let name = "yunet-2023mar+sface-2021dec".to_string();
            Some(Plan {
                files: vec![
                    Fetch::file(
                        format!("{HF}/opencv/face_detection_yunet/resolve/main/face_detection_yunet_2023mar.onnx"),
                        dir.join("det.onnx"),
                        1,
                    ),
                    Fetch::file(
                        format!("{HF}/opencv/face_recognition_sface/resolve/main/face_recognition_sface_2021dec.onnx"),
                        dir.join("rec.onnx"),
                        37,
                    ),
                ],
                then: Some((dir.join("model.json"), json!({ "name": name }))),
                name,
            })
        }
        "speech" => {
            let id = model.filter(|m| WHISPER.iter().any(|w| w.0 == *m)).unwrap_or("whisper-small");
            let int8 = variant != Some("full");
            let &(_, full_mb, int8_mb) = WHISPER.iter().find(|w| w.0 == id)?;
            let mb = if int8 { int8_mb } else { full_mb };
            let suffix = if int8 { "_quantized" } else { "" };
            let dir = speech::models_dir(data);
            let base = format!("{HF}/onnx-community/{id}/resolve/main");
            let mut files = Vec::new();
            let mut names = serde_json::Map::new();
            for (key, stem, share) in [
                ("encoder", "encoder_model", 40),
                ("decoder", "decoder_model", 30),
                ("decoder_with_past", "decoder_with_past_model", 30),
            ] {
                let file = format!("{stem}{suffix}.onnx");
                files.push(Fetch::file(format!("{base}/onnx/{file}"), dir.join(&file), mb * share / 100));
                // the large models keep their weights in a file beside the graph
                let mut weights = Fetch::file(
                    format!("{base}/onnx/{file}_data"),
                    dir.join(format!("{file}_data")),
                    0,
                );
                weights.optional = true;
                files.push(weights);
                names.insert(key.into(), file.into());
            }
            files.push(Fetch::file(format!("{base}/tokenizer.json"), dir.join("tokenizer.json"), 3));
            let name = format!("{id}{}", if int8 { "-int8" } else { "" });
            names.insert("name".into(), name.clone().into());
            Some(Plan { files, then: Some((dir.join("model.json"), Value::Object(names))), name })
        }
        "voice" => {
            let dir = voices::voices_dir(data);
            let name = "wespeaker-resnet34".to_string();
            Some(Plan {
                files: vec![Fetch::file(
                    format!("{GH}/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/wespeaker_en_voxceleb_resnet34.onnx"),
                    dir.join("voice.onnx"),
                    25,
                )],
                then: Some((dir.join("model.json"), json!({ "name": name, "model": "voice.onnx" }))),
                name,
            })
        }
        "llama" => {
            let (url, mb) = skrynia_describe::runtime_asset(&skrynia_device::Probe::detect(data))?;
            let to = skrynia_describe::runtime_dir(data);
            let f = Fetch::packed(
                url,
                Pack::Zip,
                vec![("llama-server.exe", to.join("llama-server.exe")), ("*.dll", to)],
                mb,
            );
            Some(Plan { files: vec![f], then: None, name: format!("llama.cpp {}", skrynia_describe::RUNTIME_BUILD) })
        }
        "describe" => {
            let m = skrynia_describe::current(data, &skrynia_device::Probe::detect(data))?;
            let files = skrynia_describe::files(data, &m)
                .into_iter()
                .map(|(url, to, mb)| Fetch::file(url, to, mb))
                .collect();
            let about = json!({ "id": m.id, "name": m.name, "model": m.model, "mmproj": m.mmproj });
            Some(Plan { files, then: Some((m.folder(data).join("model.json"), about)), name: m.name })
        }
        _ => None,
    }
}

/// Stopped by the user.
pub const STOPPED: &str = "зупинено";

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .try_proxy_from_env(true)
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .user_agent("skrynia-setup")
        .build()
}

/// Download `url` into `to`, saying how far it got (bytes so far, bytes in all when known). `Ok(false)`
/// when the server has no such file (404).
pub fn download(
    url: &str,
    to: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Res<bool> {
    let resp = match agent().get(url).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => return Ok(false),
        Err(ureq::Error::Status(code, _)) => return Err(format!("{url}: відповідь {code}")),
        Err(e) => return Err(format!("{url}: {e}")),
    };
    let total = resp.header("content-length").and_then(|v| v.parse().ok());
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let part = to.with_extension("part");
    let mut out = BufWriter::new(File::create(&part).map_err(|e| e.to_string())?);
    let mut body = resp.into_reader();
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    loop {
        if stop.load(Ordering::Relaxed) {
            drop(out);
            let _ = std::fs::remove_file(&part);
            return Err(STOPPED.into());
        }
        let n = body.read(&mut buf).map_err(|e| format!("{url}: {e}"))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        progress(done, total);
    }
    out.flush().map_err(|e| e.to_string())?;
    drop(out);
    if total.is_some_and(|t| t != done) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("{url}: завантаження обірвалося"));
    }
    std::fs::rename(&part, to).map_err(|e| e.to_string())?;
    Ok(true)
}

/// Whether a member's path matches a `take` entry.
fn matches(member: &str, spec: &str) -> bool {
    let member = member.replace('\\', "/");
    if let Some(ext) = spec.strip_prefix('*') {
        // `*.dll`: every member with this ending, at any depth
        let name = member.rsplit('/').next().unwrap_or(&member);
        name.to_lowercase().ends_with(&ext.to_lowercase())
    } else if let Some((dir, ext)) = spec.split_once("/*") {
        let Some((parent, name)) = member.rsplit_once('/') else {
            return false;
        };
        (parent == dir || parent.ends_with(&format!("/{dir}")))
            && name.to_lowercase().ends_with(&ext.to_lowercase())
    } else {
        member == spec || member.ends_with(&format!("/{spec}"))
    }
}

fn place(spec: &str, dest: &Path, member: &str) -> PathBuf {
    if spec.contains('*') {
        dest.join(member.replace('\\', "/").rsplit('/').next().unwrap_or(member))
    } else {
        dest.to_path_buf()
    }
}

fn write_member(mut from: impl Read, to: &Path) -> Res<()> {
    if let Some(p) = to.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let mut out = File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
    std::io::copy(&mut from, &mut out).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755));
    }
    Ok(())
}

/// Take the members a download asks for out of a packed file. Every named member (one without `*`)
/// must be there.
pub fn unpack(file: &Path, pack: Pack, take: &[(String, PathBuf)]) -> Res<()> {
    let mut found = vec![false; take.len()];
    let mut on = |name: &str, r: &mut dyn Read| -> Res<()> {
        for (i, (spec, dest)) in take.iter().enumerate() {
            if matches(name, spec) {
                write_member(r, &place(spec, dest, name))?;
                found[i] = true;
                break;
            }
        }
        Ok(())
    };
    match pack {
        Pack::File => {}
        Pack::Zip => {
            let mut z = zip::ZipArchive::new(BufReader::new(File::open(file).map_err(|e| e.to_string())?))
                .map_err(|e| e.to_string())?;
            for i in 0..z.len() {
                let mut m = z.by_index(i).map_err(|e| e.to_string())?;
                if m.is_dir() {
                    continue;
                }
                let name = m.name().to_string();
                on(&name, &mut m)?;
            }
        }
        Pack::TarGz | Pack::TarXz => {
            let raw = BufReader::new(File::open(file).map_err(|e| e.to_string())?);
            let reader: Box<dyn Read> = if pack == Pack::TarGz {
                Box::new(flate2::read::GzDecoder::new(raw))
            } else {
                // lzma-rs unpacks into memory, which is fine for one program's archive
                let mut raw = raw;
                let mut out = Vec::new();
                lzma_rs::xz_decompress(&mut raw, &mut out).map_err(|e| format!("xz: {e}"))?;
                Box::new(std::io::Cursor::new(out))
            };
            let mut t = tar::Archive::new(reader);
            for e in t.entries().map_err(|e| e.to_string())? {
                let mut e = e.map_err(|e| e.to_string())?;
                if !e.header().entry_type().is_file() {
                    continue;
                }
                let name = e.path().map_err(|e| e.to_string())?.to_string_lossy().to_string();
                on(&name, &mut e)?;
            }
        }
    }
    for (i, (spec, _)) in take.iter().enumerate() {
        if !found[i] && !spec.contains('*') {
            return Err(format!("у завантаженому немає {spec}"));
        }
    }
    Ok(())
}

/// Carry out a plan: download each file into `scratch`, unpack or move it into place, then write the
/// part's description. `progress` gets the bytes done and the bytes expected in all (the plan's sizes
/// until the server says the real ones).
pub fn run(
    plan: &Plan,
    scratch: &Path,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Res<()> {
    std::fs::create_dir_all(scratch).map_err(|e| e.to_string())?;
    let mut expected: Vec<u64> = plan.files.iter().map(|f| f.mb * 1024 * 1024).collect();
    let mut done_before = 0u64;
    for (i, f) in plan.files.iter().enumerate() {
        let tmp = scratch.join(format!("{i}.download"));
        let got = download(&f.url, &tmp, stop, &mut |done, total| {
            if let Some(t) = total {
                expected[i] = t;
            }
            let all: u64 = expected.iter().sum();
            progress(done_before + done, all.max(done_before + done));
        })?;
        if !got {
            if f.optional {
                expected[i] = 0;
                continue;
            }
            return Err(format!("{}: немає такого файла", f.url));
        }
        done_before += std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
        match f.pack {
            Pack::File => {
                let to = f.to.as_ref().ok_or("нема куди класти файл")?;
                if let Some(p) = to.parent() {
                    std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                if std::fs::rename(&tmp, to).is_err() {
                    std::fs::copy(&tmp, to).map_err(|e| e.to_string())?;
                    let _ = std::fs::remove_file(&tmp);
                }
            }
            pack => {
                let r = unpack(&tmp, pack, &f.take);
                let _ = std::fs::remove_file(&tmp);
                r?;
            }
        }
    }
    if let Some((path, v)) = &plan.then {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, v.to_string()).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_dir_all(scratch);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn members_are_matched_by_their_end() {
        assert!(matches("ffmpeg-x/bin/ffmpeg.exe", "bin/ffmpeg.exe"));
        assert!(!matches("ffmpeg-x/bin/ffprobe.exe", "bin/ffmpeg.exe"));
        assert!(matches("ffmpeg-x/bin/avcodec-61.dll", "bin/*.dll"));
        assert!(!matches("ffmpeg-x/lib/avcodec.dll", "bin/*.dll"));
        assert!(matches("runtimes/win-x64/native/onnxruntime.dll", "runtimes/win-x64/native/onnxruntime.dll"));
        assert!(matches("llama-server.exe", "llama-server.exe"));
        assert!(matches("ggml-vulkan.dll", "*.dll"));
        assert!(matches("build/bin/llama.dll", "*.dll"));
        assert!(!matches("llama-server.exe", "*.dll"));
    }

    #[test]
    fn unpacks_a_zip_and_a_tgz() {
        let d = tempfile::tempdir().unwrap();
        let zp = d.path().join("a.zip");
        {
            let mut z = zip::ZipWriter::new(File::create(&zp).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            for n in ["top/bin/ffmpeg.exe", "top/bin/a.dll", "top/doc/readme.txt"] {
                z.start_file(n, o).unwrap();
                z.write_all(n.as_bytes()).unwrap();
            }
            z.finish().unwrap();
        }
        let out = d.path().join("out");
        unpack(
            &zp,
            Pack::Zip,
            &[("bin/ffmpeg.exe".into(), out.join("ffmpeg.exe")), ("bin/*.dll".into(), out.clone())],
        )
        .unwrap();
        assert!(out.join("ffmpeg.exe").is_file() && out.join("a.dll").is_file());
        assert!(!out.join("readme.txt").exists());
        assert!(unpack(&zp, Pack::Zip, &[("bin/nope".into(), out.join("x"))]).is_err());

        let tp = d.path().join("a.tgz");
        {
            let gz = flate2::write::GzEncoder::new(File::create(&tp).unwrap(), flate2::Compression::fast());
            let mut t = tar::Builder::new(gz);
            let mut h = tar::Header::new_gnu();
            h.set_size(3);
            h.set_mode(0o644);
            h.set_cksum();
            t.append_data(&mut h, "rt-1.0/lib/libonnxruntime.so.1.0", &b"abc"[..]).unwrap();
            t.into_inner().unwrap().finish().unwrap();
        }
        unpack(&tp, Pack::TarGz, &[("lib/libonnxruntime.so.1.0".into(), out.join("libonnxruntime.so"))]).unwrap();
        assert_eq!(std::fs::read(out.join("libonnxruntime.so")).unwrap(), b"abc");
    }

    #[test]
    fn every_part_has_a_plan_here() {
        let d = tempfile::tempdir().unwrap();
        for k in ["ocr", "faces", "speech", "voice"] {
            let p = plan(d.path(), k, None, None).unwrap();
            assert!(p.mb() > 0 && p.then.is_some(), "{k}");
        }
        let s = plan(d.path(), "speech", Some("whisper-large-v3-turbo"), Some("full")).unwrap();
        assert!(s.files.iter().any(|f| f.optional && f.url.ends_with("encoder_model.onnx_data")));
        assert_eq!(s.name, "whisper-large-v3-turbo");
        assert!(plan(d.path(), "nothing", None, None).is_none());
        let p = plan(d.path(), "describe", None, None).unwrap();
        assert_eq!(p.files.len(), 2);
        assert!(p.files.iter().all(|f| f.url.starts_with("https://huggingface.co/") && f.url.ends_with(".gguf")));
        // the runtime has a tested build for Windows only; elsewhere the window says it is not available
        assert_eq!(plan(d.path(), "llama", None, None).is_some(), cfg!(all(windows, target_arch = "x86_64")));
    }
}
