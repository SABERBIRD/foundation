//! What the archive can do and installing it at one press: «Текст на фото», «Обличчя», «Мовлення»,
//! «Голоси», «Відео й звук». Each is made of setup parts (the runtime, the models, ffmpeg); the user sees
//! only the feature, its size and one button. The model that fits this device is chosen by the device
//! check, and pressing «Встановити» confirms that choice for the job (nothing else to accept).

use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde_json::{json, Value};
use skrynia_device::probe::Probe;
use skrynia_device::{profile, Job};
use skrynia_setup::fetch;

use crate::{device, Core, Res};

/// One feature: its key, its name, what it gives, the setup parts it needs and the device job whose
/// model it installs.
pub struct Feature {
    pub key: &'static str,
    pub name: &'static str,
    pub gives: &'static str,
    pub parts: &'static [&'static str],
    pub job: Option<Job>,
}

pub const FEATURES: &[Feature] = &[
    Feature {
        key: "text",
        name: "Текст на фото",
        gives: "Знаходить фото й скани за словами, що на них написані",
        parts: &["onnxruntime", "ocr"],
        job: Some(Job::Ocr),
    },
    Feature {
        key: "faces",
        name: "Обличчя",
        gives: "Збирає фото тих самих людей на сторінці «Люди»",
        parts: &["onnxruntime", "faces"],
        job: Some(Job::Faces),
    },
    Feature {
        key: "speech",
        name: "Мовлення",
        gives: "Диктування, розповіді голосом і текст із записів",
        parts: &["onnxruntime", "ffmpeg", "speech"],
        job: Some(Job::Speech),
    },
    Feature {
        key: "voices",
        name: "Голоси",
        gives: "Розрізняє, хто говорить у записі",
        parts: &["onnxruntime", "ffmpeg", "voice"],
        job: Some(Job::Voices),
    },
    Feature {
        key: "describe",
        name: "Опис фото",
        gives: "Описує, що на фото, і знаходить фото за цим описом",
        parts: &["llama", "describe"],
        job: None,
    },
    Feature {
        key: "video",
        name: "Відео й звук",
        gives: "Кадри з відео, відтворення відео з iPhone і звук із записів",
        parts: &["ffmpeg"],
        job: None,
    },
];

pub fn feature(key: &str) -> Option<&'static Feature> {
    FEATURES.iter().find(|f| f.key == key)
}

fn installed_parts(data: &Path) -> Vec<&'static str> {
    skrynia_setup::parts(data)
        .into_iter()
        .filter(|p| p.installed.is_some())
        .map(|p| p.key)
        .collect()
}

/// The speech model and precision the device check picked (confirmed first, else proposed).
fn speech_choice(data: &Path) -> (Option<String>, Option<String>) {
    let state = device::confirmed(data);
    let pick = state
        .as_ref()
        .and_then(|s| {
            s.confirmed
                .get(Job::Speech)
                .or_else(|| s.suggested.get(Job::Speech))
                .cloned()
        })
        .or_else(|| {
            profile::choose(&Probe::recent(data), None)
                .get(Job::Speech)
                .cloned()
        });
    match pick {
        Some(p) => (Some(p.model), Some(p.variant)),
        None => (None, None),
    }
}

fn plan_of(data: &Path, part: &str) -> Option<fetch::Plan> {
    let (model, variant) = if part == "speech" {
        speech_choice(data)
    } else {
        (None, None)
    };
    fetch::plan(data, part, model.as_deref(), variant.as_deref())
}

/// Every feature with its state: `installed`, `available` (with the download size of what is still
/// missing) or `unavailable` on this computer.
pub fn list(data: &Path) -> Value {
    let have = installed_parts(data);
    Value::Array(
        FEATURES
            .iter()
            .map(|f| {
                let missing: Vec<&str> = f
                    .parts
                    .iter()
                    .copied()
                    .filter(|p| !have.contains(p))
                    .collect();
                let plans: Vec<Option<fetch::Plan>> =
                    missing.iter().map(|p| plan_of(data, p)).collect();
                let state = if missing.is_empty() {
                    "installed"
                } else if plans.iter().any(Option::is_none) {
                    "unavailable"
                } else {
                    "available"
                };
                let mb: u64 = plans.iter().flatten().map(fetch::Plan::mb).sum();
                json!({ "key": f.key, "name": f.name, "gives": f.gives, "state": state, "mb": mb })
            })
            .collect(),
    )
}

/// Whether a feature is installed.
pub fn ready(data: &Path, key: &str) -> bool {
    let have = installed_parts(data);
    feature(key).is_some_and(|f| f.parts.iter().all(|p| have.contains(p)))
}

/// Install a feature: fetch every part it still misses, then confirm the device's choice for its job.
/// `progress` gets the bytes done and expected over the whole feature.
pub fn install(
    core: &Core,
    key: &str,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Res<Value> {
    let data = &core.data;
    let f = feature(key).ok_or_else(|| format!("невідома можливість «{key}»"))?;
    let have = installed_parts(data);
    let plans: Vec<(&str, fetch::Plan)> = f
        .parts
        .iter()
        .copied()
        .filter(|p| !have.contains(p))
        .map(|p| {
            plan_of(data, p)
                .map(|pl| (p, pl))
                .ok_or_else(|| "недоступно на цьому комп'ютері".to_string())
        })
        .collect::<Res<_>>()?;
    let mut sizes: Vec<u64> = plans.iter().map(|(_, p)| p.mb() * 1024 * 1024).collect();
    let mut before = 0u64;
    for (i, (part, plan)) in plans.iter().enumerate() {
        let scratch = data.join(".skrynia").join("завантаження").join(part);
        fetch::run(plan, &scratch, stop, &mut |done, total| {
            sizes[i] = total;
            let all: u64 = sizes.iter().sum();
            progress(before + done, all);
        })?;
        before += sizes[i];
    }
    if let Some(job) = f.job {
        let confirmed = device::confirmed(data).is_some_and(|s| s.confirmed.get(job).is_some());
        if !confirmed {
            // pressing «Встановити» is the user's yes to the model the device check picked
            device::accept(core, &[job.key().to_string()])?;
        }
    }
    Ok(list(data))
}

/// The runtime library would not open (a broken download, another version): put it aside so the
/// feature shows as missing it and one press downloads it again. A library this process already holds
/// cannot be moved on Windows: then the window asks to reopen Скриня.
pub fn set_runtime_aside(data: &Path) -> Res<()> {
    let lib = skrynia_ocr::onnx::runtime_path(data);
    if !lib.is_file() {
        return Ok(());
    }
    let aside = lib.with_extension("broken");
    let _ = std::fs::remove_file(&aside);
    std::fs::rename(&lib, &aside).map_err(|_| {
        "Скриня ще тримає цю частину. Закрий і знову відкрий Скриню, потім натисни ще раз."
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn features_are_listed_with_sizes() {
        let d = tempfile::tempdir().unwrap();
        let l = list(d.path());
        let a = l.as_array().unwrap();
        assert_eq!(a.len(), FEATURES.len());
        for f in a {
            assert_ne!(f["state"], "installed");
            if f["state"] == "available" {
                assert!(f["mb"].as_u64().unwrap() > 0);
            }
        }
        assert!(!ready(d.path(), "speech"));
    }

    #[test]
    fn a_broken_runtime_is_put_aside() {
        let d = tempfile::tempdir().unwrap();
        let lib = skrynia_ocr::onnx::runtime_path(d.path());
        std::fs::create_dir_all(lib.parent().unwrap()).unwrap();
        std::fs::write(&lib, b"junk").unwrap();
        // the library cannot be opened: a plain error, not a panic
        let e = skrynia_ocr::onnx::runtime(d.path()).unwrap_err();
        assert!(e.starts_with(skrynia_ocr::onnx::RUNTIME_BROKEN), "{e}");
        set_runtime_aside(d.path()).unwrap();
        assert!(!lib.exists());
        assert!(lib.with_extension("broken").is_file());
        set_runtime_aside(d.path()).unwrap();
    }
}
