//! The setup step: which tools and models are installed, and installing the files the user downloaded
//! (ffmpeg, ONNX Runtime, the text, face, speech and voice models) into the data folder.
//!
//! This is the only place that puts tools or models in. Nothing here runs when the program starts, and
//! nothing is fetched from the network: the user downloads the files and the window or `skrynia-rs
//! setup` copies them in.

pub mod fetch;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};
use skrynia_faces::onnx as faces;
use skrynia_media::tools::{tools_dir, Tools};
use skrynia_ocr::onnx as ocr;
use skrynia_speech::{onnx as speech, voices};

pub type Res<T> = Result<T, String>;

/// One thing the setup step installs.
#[derive(Debug, Clone)]
pub struct Part {
    pub key: &'static str,
    pub name: &'static str,
    /// What it gives the archive.
    pub gives: &'static str,
    /// Where it is installed and under which name, when it is.
    pub installed: Option<String>,
    /// What the user points at to install it.
    pub fields: Vec<Field>,
}

/// One file or folder the user points at.
#[derive(Debug, Clone)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub folder: bool,
    pub optional: bool,
}

const fn file(key: &'static str, label: &'static str) -> Field {
    Field {
        key,
        label,
        folder: false,
        optional: false,
    }
}

const fn opt(key: &'static str, label: &'static str) -> Field {
    Field {
        key,
        label,
        folder: false,
        optional: true,
    }
}

fn shown(name: &str, dir: Option<&Path>) -> String {
    match dir {
        Some(d) => format!("{name} ({})", d.display()),
        None => name.to_owned(),
    }
}

/// Everything the setup step installs, with what is installed now.
pub fn parts(data: &Path) -> Vec<Part> {
    let runtime = ocr::runtime_path(data);
    vec![
        Part {
            key: "ffmpeg",
            name: "ffmpeg",
            gives: "відео й звук: копії MOV, кадри для тексту й облич, звук для мовлення",
            installed: Tools::locate(data).ffmpeg.map(|p| p.display().to_string()),
            fields: vec![file("file", "ffmpeg.exe")],
        },
        Part {
            key: "onnxruntime",
            name: "ONNX Runtime",
            gives: "запуск усіх моделей (на відеокарті через DirectML, якщо вона є)",
            installed: runtime.is_file().then(|| runtime.display().to_string()),
            fields: vec![file("file", "onnxruntime.dll")],
        },
        Part {
            key: "ocr",
            name: "Моделі тексту",
            gives: "текст на фото, сканах і кадрах відео",
            installed: ocr::Models::locate(data)
                .ok()
                .map(|m| shown(&m.name, m.det.parent())),
            fields: vec![
                file("det", "модель пошуку тексту (det .onnx)"),
                file("rec", "модель читання тексту (rec .onnx)"),
                file("dict", "словник символів (.txt)"),
                opt("name", "назва набору (необов'язково)"),
            ],
        },
        Part {
            key: "faces",
            name: "Моделі облич",
            gives: "обличчя на фото й відео (імена дає тільки людина)",
            installed: faces::Models::locate(data)
                .ok()
                .map(|m| shown(&m.name, m.det.parent())),
            fields: vec![
                file("det", "модель пошуку облич (det .onnx)"),
                file("rec", "модель розпізнавання облич (rec .onnx)"),
                opt("name", "назва набору (необов'язково)"),
            ],
        },
        Part {
            key: "speech",
            name: "Модель мовлення",
            gives: "текст із голосових нотаток, аудіо й відео",
            installed: speech::Models::locate(data)
                .ok()
                .map(|m| shown(&m.name, m.encoder.parent())),
            fields: vec![
                Field {
                    key: "folder",
                    label: "папка моделі Whisper (з tokenizer.json і папкою onnx)",
                    folder: true,
                    optional: false,
                },
                opt("variant", "варіант: full або quantized (необов'язково)"),
                opt("name", "назва (необов'язково)"),
            ],
        },
        Part {
            key: "llama",
            name: "llama.cpp",
            gives: "запуск моделі, що описує фото",
            installed: skrynia_describe::runtime_installed(data)
                .then(|| skrynia_describe::server_path(data).display().to_string()),
            fields: vec![],
        },
        Part {
            key: "describe",
            name: "Модель опису фото",
            gives: "опис того, що на фото",
            installed: skrynia_describe::current(data, &skrynia_device::Probe::recent(data))
                .filter(|m| m.installed(data))
                .map(|m| shown(&m.name, Some(&m.folder(data)))),
            fields: vec![],
        },
        Part {
            key: "voice",
            name: "Модель голосів",
            gives: "хто говорить у записі",
            installed: voices::VoiceModel::locate(data)
                .ok()
                .map(|m| format!("{} ({})", m.name, m.path.display())),
            fields: vec![
                file("file", "модель голосів (.onnx)"),
                opt("name", "назва (необов'язково)"),
                opt(
                    "same",
                    "поріг «той самий голос», від -1 до 1 (необов'язково)",
                ),
            ],
        },
    ]
}

/// [`parts`] as the window shows them.
pub fn parts_json(data: &Path) -> Value {
    Value::Array(
        parts(data)
            .into_iter()
            // the parts installed only by their feature's button have nothing to point at
            .filter(|p| !p.fields.is_empty())
            .map(|p| {
                json!({
                    "key": p.key, "name": p.name, "gives": p.gives, "installed": p.installed,
                    "fields": p.fields.iter().map(|f| json!({
                        "key": f.key, "label": f.label, "folder": f.folder, "optional": f.optional,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Copy `src` into `dir` as `name`.
pub fn copy_into(src: &str, dir: &Path, name: &str) -> Res<PathBuf> {
    let src = PathBuf::from(src.trim().trim_matches('"'));
    if !src.is_file() {
        return Err(format!("немає файла {}", src.display()));
    }
    std::fs::create_dir_all(dir).map_err(err)?;
    let to = dir.join(name);
    std::fs::copy(&src, &to).map_err(|e| format!("{}: {e}", src.display()))?;
    Ok(to)
}

/// Install one part from the files the user pointed at (`values`: field key → path or text). Says what
/// was installed where.
pub fn install(data: &Path, key: &str, values: &HashMap<String, String>) -> Res<String> {
    let get = |k: &str| values.get(k).map(|v| v.trim()).filter(|v| !v.is_empty());
    let need = |k: &str, what: &str| get(k).ok_or_else(|| format!("вкажи {what}"));
    match key {
        "ffmpeg" => {
            let f = need("file", "файл ffmpeg")?;
            let tools = tools_dir(data);
            let name = if cfg!(windows) {
                "ffmpeg.exe"
            } else {
                "ffmpeg"
            };
            let to = copy_into(f, &tools, name)?;
            // ffmpeg's own libraries, when it comes as a "shared" build
            if let Some(dir) = Path::new(f).parent().filter(|d| d.is_dir()) {
                for e in std::fs::read_dir(dir).map_err(err)?.flatten() {
                    let p = e.path();
                    if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) {
                        std::fs::copy(&p, tools.join(e.file_name())).map_err(err)?;
                    }
                }
            }
            Ok(format!("ffmpeg → {}", to.display()))
        }
        "onnxruntime" => {
            let f = need("file", "файл ONNX Runtime")?;
            let target = ocr::runtime_path(data);
            let tools = tools_dir(data);
            let name = target
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let to = copy_into(f, &tools, &name)?;
            // the runtime's companions (providers, DirectML) from the same folder
            if let Some(dir) = Path::new(f).parent().filter(|d| d.is_dir()) {
                for e in std::fs::read_dir(dir).map_err(err)?.flatten() {
                    let n = e.file_name().to_string_lossy().to_lowercase();
                    if (n.starts_with("onnxruntime") || n.starts_with("directml"))
                        && e.path() != Path::new(f)
                    {
                        std::fs::copy(e.path(), tools.join(e.file_name())).map_err(err)?;
                    }
                }
            }
            Ok(format!("ONNX Runtime → {}", to.display()))
        }
        "ocr" => {
            let (det, rec, dict) = (get("det"), get("rec"), get("dict"));
            let (Some(det), Some(rec), Some(dict)) = (det, rec, dict) else {
                return Err("для моделей тексту потрібні всі три файли: det, rec і словник".into());
            };
            let dir = ocr::models_dir(data);
            copy_into(det, &dir, "det.onnx")?;
            copy_into(rec, &dir, "rec.onnx")?;
            copy_into(dict, &dir, "dict.txt")?;
            let name = get("name").unwrap_or("ppocr");
            std::fs::write(dir.join("model.json"), json!({ "name": name }).to_string())
                .map_err(err)?;
            Ok(format!("Моделі тексту ({name}) → {}", dir.display()))
        }
        "faces" => {
            let (Some(det), Some(rec)) = (get("det"), get("rec")) else {
                return Err("для моделей облич потрібні обидва файли: det і rec".into());
            };
            let dir = faces::models_dir(data);
            copy_into(det, &dir, "det.onnx")?;
            copy_into(rec, &dir, "rec.onnx")?;
            let name = get("name").unwrap_or("yunet+sface");
            std::fs::write(dir.join("model.json"), json!({ "name": name }).to_string())
                .map_err(err)?;
            Ok(format!("Моделі облич ({name}) → {}", dir.display()))
        }
        "speech" => {
            let folder = need("folder", "папку моделі мовлення")?;
            let name = install_speech(data, Path::new(folder), get("variant"), get("name"))?;
            Ok(format!(
                "Модель мовлення ({name}) → {}",
                speech::models_dir(data).display()
            ))
        }
        "voice" => {
            let f = need("file", "файл моделі голосів")?;
            let dir = voices::voices_dir(data);
            copy_into(f, &dir, "voice.onnx")?;
            let name = get("name").map_or_else(
                || {
                    Path::new(f)
                        .file_stem()
                        .map_or("voices".to_string(), |n| n.to_string_lossy().to_string())
                },
                str::to_string,
            );
            let mut model = json!({ "name": name, "model": "voice.onnx" });
            if let Some(v) = get("same") {
                let same: f64 = v
                    .replace(',', ".")
                    .parse()
                    .ok()
                    .filter(|x: &f64| (-1.0..=1.0).contains(x))
                    .ok_or("поріг голосу: число від -1 до 1, наприклад 0.5")?;
                model["same"] = same.into();
            }
            std::fs::write(dir.join("model.json"), model.to_string()).map_err(err)?;
            Ok(format!("Модель голосів ({name}) → {}", dir.display()))
        }
        "llama" | "describe" => Err("це встановлюється кнопкою «Встановити» в «Опис фото»".into()),
        _ => Err(format!("невідома частина налаштування: {key}")),
    }
}

/// Copy a Whisper-type ONNX model from the folder the user downloaded (with its `onnx` subfolder and
/// `tokenizer.json`): the encoder, the decoder and the decoder with past of one variant, each with its
/// weights file beside it (`….onnx_data`), under their own names.
pub fn install_speech(
    data: &Path,
    folder: &Path,
    variant: Option<&str>,
    name: Option<&str>,
) -> Res<String> {
    if !folder.is_dir() {
        return Err(format!("немає папки {}", folder.display()));
    }
    let onnx_dir = if folder.join("onnx").is_dir() {
        folder.join("onnx")
    } else {
        folder.to_path_buf()
    };
    let tokenizer = [
        folder.join("tokenizer.json"),
        onnx_dir.join("tokenizer.json"),
    ]
    .into_iter()
    .find(|p| p.is_file())
    .ok_or_else(|| format!("у {} немає tokenizer.json", folder.display()))?;
    let variants: Vec<String> = match variant {
        Some(v) if v.is_empty() || v == "full" => vec![String::new()],
        Some(v) => vec![format!("_{}", v.trim_start_matches('_'))],
        // full precision suits a graphics card; the smaller int8 file the processor
        None => vec![String::new(), "_quantized".into()],
    };
    let Some(suffix) = variants
        .iter()
        .find(|v| onnx_dir.join(format!("encoder_model{v}.onnx")).is_file())
    else {
        let mut found: Vec<String> = std::fs::read_dir(&onnx_dir)
            .map_err(err)?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("encoder_model") && n.ends_with(".onnx"))
            .collect();
        found.sort();
        return Err(format!(
            "у {} немає encoder_model{}.onnx; є: {}",
            onnx_dir.display(),
            variants[0],
            if found.is_empty() {
                "нічого".to_string()
            } else {
                found.join(", ")
            }
        ));
    };
    let dir = speech::models_dir(data);
    std::fs::create_dir_all(&dir).map_err(err)?;
    let mut names = Map::new();
    for (key, stem) in [
        ("encoder", "encoder_model"),
        ("decoder", "decoder_model"),
        ("decoder_with_past", "decoder_with_past_model"),
    ] {
        let file = format!("{stem}{suffix}.onnx");
        if !onnx_dir.join(&file).is_file() {
            if key == "decoder_with_past" {
                continue;
            }
            return Err(format!("у {} немає {file}", onnx_dir.display()));
        }
        for e in std::fs::read_dir(&onnx_dir).map_err(err)?.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n == file || n.starts_with(&format!("{file}_data")) {
                copy_into(&e.path().to_string_lossy(), &dir, &n)?;
            }
        }
        names.insert(key.into(), file.into());
    }
    copy_into(&tokenizer.to_string_lossy(), &dir, "tokenizer.json")?;
    let name = name.map_or_else(
        || {
            let base = folder
                .file_name()
                .map_or("whisper".to_string(), |n| n.to_string_lossy().to_string());
            format!("{base}{suffix}")
        },
        str::to_string,
    );
    names.insert("name".into(), name.clone().into());
    std::fs::write(dir.join("model.json"), Value::Object(names).to_string()).map_err(err)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vals(kv: &[(&str, &Path)]) -> HashMap<String, String> {
        kv.iter()
            .map(|(k, p)| (k.to_string(), p.display().to_string()))
            .collect()
    }

    #[test]
    fn installs_what_the_user_points_at() {
        let data = tempfile::tempdir().unwrap();
        let dl = tempfile::tempdir().unwrap();
        let before = parts(data.path());
        assert!(before.iter().all(|p| p.installed.is_none()));
        for n in ["det.onnx", "rec.onnx", "keys.txt", "voices.onnx"] {
            std::fs::write(dl.path().join(n), b"x").unwrap();
        }
        assert!(install(
            data.path(),
            "ocr",
            &vals(&[("det", &dl.path().join("det.onnx"))])
        )
        .is_err());
        install(
            data.path(),
            "ocr",
            &vals(&[
                ("det", &dl.path().join("det.onnx")),
                ("rec", &dl.path().join("rec.onnx")),
                ("dict", &dl.path().join("keys.txt")),
            ]),
        )
        .unwrap();
        install(
            data.path(),
            "voice",
            &vals(&[("file", &dl.path().join("voices.onnx"))]),
        )
        .unwrap();
        let after = parts(data.path());
        let by = |k: &str| after.iter().find(|p| p.key == k).unwrap().installed.clone();
        assert!(by("ocr").unwrap().starts_with("ppocr"));
        assert!(by("voice").unwrap().starts_with("voices"));
        assert!(by("faces").is_none());
        assert!(install(data.path(), "speech", &vals(&[("folder", dl.path())])).is_err());
        assert!(install(data.path(), "нема", &HashMap::new()).is_err());
    }
}
