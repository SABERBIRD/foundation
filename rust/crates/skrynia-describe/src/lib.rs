//! Describing photos with a local model that sees pictures (llama.cpp's `llama-server` with a GGUF model
//! and its picture part, the mmproj file).
//!
//! What the user gets, without downloading anything to find out:
//!
//! - the list of models ([`all`]): the ones in `catalog.json`, shipped with the program and updated with it,
//!   plus the ones the user added by their Hugging Face name ([`lookup`], [`add_own`]);
//! - for each, whether it fits this device ([`judge`]): «Піде добре» (all of it on the graphics card),
//!   «Буде повільно» (part or all of it on the processor) or «Не влізе», with about how long 1000 photos
//!   take. It is worked out from the files' sizes and what the device check saw, before any download;
//! - one model marked as recommended ([`recommend`]): the best one that fits the card, else the quickest
//!   one that runs at all. There is always a choice: the smallest model runs on the processor too;
//! - what installing the chosen one takes ([`files`], [`runtime_asset`]), for the setup step's one button.
//!
//! Nothing here runs a model or downloads one; looking up the user's own model reads only the list of
//! its files.

pub mod job;
pub mod server;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};
use skrynia_device::probe::Probe;

pub type Res<T> = Result<T, String>;

/// The llama.cpp build the runtime is fetched from (15 October 2026). Its server is started with explicit
/// flags only, so a later build can replace it by changing this line.
pub const RUNTIME_BUILD: &str = "b11669";

const HF: &str = "https://huggingface.co";

/// Where the description models live: `<data>/моделі/describe`.
pub fn dir(data: &Path) -> PathBuf {
    data.join("моделі").join("describe")
}

/// Where the runtime lives: `<data>/інструменти/llama`.
pub fn runtime_dir(data: &Path) -> PathBuf {
    data.join("інструменти").join("llama")
}

/// The server program, where the setup step puts it.
pub fn server_path(data: &Path) -> PathBuf {
    runtime_dir(data).join(if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    })
}

pub fn runtime_installed(data: &Path) -> bool {
    server_path(data).is_file()
}

/// One model that describes photos.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// The Hugging Face repository, `owner/name`.
    pub repo: String,
    /// The model file and the picture part, with their download sizes in MB.
    pub model: String,
    pub model_mb: u64,
    pub mmproj: String,
    pub mmproj_mb: u64,
    /// Billions of parameters (estimated from the file size for the user's own models).
    pub params: f64,
    /// Rough marks 1–5 (0: not known, as for the user's own models).
    pub quality: u8,
    pub ukrainian: u8,
    pub note: String,
    /// Added by the user.
    pub own: bool,
}

impl Model {
    fn from_json(v: &Value, own: bool) -> Option<Model> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let n = |k: &str| v.get(k).and_then(Value::as_u64);
        Some(Model {
            id: s("id")?,
            name: s("name")?,
            repo: s("repo")?,
            model: s("model")?,
            model_mb: n("model_mb")?,
            mmproj: s("mmproj")?,
            mmproj_mb: n("mmproj_mb")?,
            params: v.get("params").and_then(Value::as_f64).unwrap_or(0.0),
            quality: n("quality").unwrap_or(0).min(5) as u8,
            ukrainian: n("ukrainian").unwrap_or(0).min(5) as u8,
            note: s("note").unwrap_or_default(),
            own,
        })
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id, "name": self.name, "repo": self.repo,
            "model": self.model, "model_mb": self.model_mb,
            "mmproj": self.mmproj, "mmproj_mb": self.mmproj_mb,
            "params": self.params, "quality": self.quality, "ukrainian": self.ukrainian,
            "note": self.note,
        })
    }

    /// What is downloaded, MB.
    pub fn download_mb(&self) -> u64 {
        self.model_mb + self.mmproj_mb
    }

    /// The memory it takes while describing, MB: the files, plus the context of one photo and its answer
    /// (4096 tokens) and the working buffers, which grow with the model.
    pub fn need_mb(&self) -> u64 {
        self.download_mb() + 700 + (60.0 * self.params.max(1.0)) as u64
    }

    /// The folder its files go into (one per model, so switching back costs no download).
    pub fn folder(&self, data: &Path) -> PathBuf {
        let safe: String = self
            .id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        dir(data).join(safe)
    }

    pub fn installed(&self, data: &Path) -> bool {
        let f = self.folder(data);
        f.join(&self.model).is_file() && f.join(&self.mmproj).is_file()
    }
}

fn parse_list(text: &str, own: bool) -> Vec<Model> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("models").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| Model::from_json(m, own))
        .collect()
}

/// The models shipped with the program.
pub fn bundled() -> Vec<Model> {
    parse_list(include_str!("../catalog.json"), false)
}

fn own_path(data: &Path) -> PathBuf {
    dir(data).join("own.json")
}

/// The models the user added.
pub fn own(data: &Path) -> Vec<Model> {
    std::fs::read_to_string(own_path(data))
        .map(|t| parse_list(&t, true))
        .unwrap_or_default()
}

/// Every model: the shipped ones, then the user's own.
pub fn all(data: &Path) -> Vec<Model> {
    let mut v = bundled();
    for m in own(data) {
        if !v
            .iter()
            .any(|b| b.repo.eq_ignore_ascii_case(&m.repo) && b.model == m.model)
        {
            v.push(m);
        }
    }
    v
}

pub fn find(data: &Path, id: &str) -> Option<Model> {
    all(data).into_iter().find(|m| m.id == id)
}

/// Keep a model the user added (replacing one with the same name).
pub fn add_own(data: &Path, m: &Model) -> Res<()> {
    let mut list: Vec<Model> = own(data).into_iter().filter(|o| o.id != m.id).collect();
    list.push(m.clone());
    std::fs::create_dir_all(dir(data)).map_err(|e| e.to_string())?;
    let v = json!({ "models": list.iter().map(Model::to_json).collect::<Vec<_>>() });
    std::fs::write(
        own_path(data),
        serde_json::to_string_pretty(&v).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())
}

/// Whether a model fits this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    Good,
    Slow,
    NoFit,
}

impl Fit {
    pub fn key(self) -> &'static str {
        match self {
            Fit::Good => "good",
            Fit::Slow => "slow",
            Fit::NoFit => "nofit",
        }
    }

    pub fn uk(self) -> &'static str {
        match self {
            Fit::Good => "Піде добре",
            Fit::Slow => "Буде повільно",
            Fit::NoFit => "Не влізе",
        }
    }
}

/// How a model would run here.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub fit: Fit,
    /// `gpu` (all on the card), `mixed` (part on the card, part on the processor), `cpu`, or `""`.
    pub place: &'static str,
    /// About how many seconds one photo takes (0 when it does not fit).
    pub sec_per_photo: f64,
}

impl Verdict {
    /// About how many hours 1000 photos take.
    pub fn hours_per_1000(&self) -> f64 {
        self.sec_per_photo * 1000.0 / 3600.0
    }
}

/// Memory the system and other programs keep for themselves, MB.
const KEEP_RAM_MB: u64 = 4000;
const KEEP_VRAM_MB: u64 = 500;

/// Whether `m` fits this device and about how fast it is, from the sizes alone. The speeds are rough:
/// a 7–8B model on a GTX 1070 describes a photo in about 10–20 seconds, as the earlier Скриня measured.
pub fn judge(m: &Model, p: &Probe) -> Verdict {
    let need = m.need_mb();
    let vram = p
        .best_gpu()
        .filter(|g| g.discrete() && g.vram_mb > 0)
        .map_or(0, |g| g.vram_mb.saturating_sub(KEEP_VRAM_MB));
    let ram = p.ram_mb.saturating_sub(KEEP_RAM_MB);
    let params = m.params.max(1.0);
    let on_card = 3.0 + 1.3 * params;
    let on_cpu = (10.0 + 8.0 * params) * 8.0 / (p.threads.max(2) as f64);
    if vram > 0 && need <= vram {
        Verdict {
            fit: Fit::Good,
            place: "gpu",
            sec_per_photo: on_card,
        }
    } else if vram > 0 && need <= vram + ram {
        Verdict {
            fit: Fit::Slow,
            place: "mixed",
            sec_per_photo: (on_card * 3.0).min(on_cpu),
        }
    } else if need <= ram {
        Verdict {
            fit: Fit::Slow,
            place: "cpu",
            sec_per_photo: on_cpu,
        }
    } else {
        Verdict {
            fit: Fit::NoFit,
            place: "",
            sec_per_photo: 0.0,
        }
    }
}

/// The model to offer first: the best one that runs on the card, else the quickest one that runs at all.
pub fn recommend(models: &[Model], p: &Probe) -> Option<String> {
    let judged: Vec<(&Model, Verdict)> = models
        .iter()
        .filter(|m| !m.own)
        .map(|m| (m, judge(m, p)))
        .collect();
    let good = judged
        .iter()
        .filter(|(_, v)| v.fit == Fit::Good)
        .max_by(|(a, _), (b, _)| {
            (a.quality, a.ukrainian)
                .cmp(&(b.quality, b.ukrainian))
                .then(b.need_mb().cmp(&a.need_mb()))
        });
    if let Some((m, _)) = good {
        return Some(m.id.clone());
    }
    judged
        .iter()
        .filter(|(_, v)| v.fit == Fit::Slow)
        .min_by(|(_, a), (_, b)| a.sec_per_photo.total_cmp(&b.sec_per_photo))
        .map(|(m, _)| m.id.clone())
}

fn choice_path(data: &Path) -> PathBuf {
    dir(data).join("choice.json")
}

/// The model the user chose, if they did.
pub fn chosen(data: &Path) -> Option<String> {
    let t = std::fs::read_to_string(choice_path(data)).ok()?;
    serde_json::from_str::<Value>(&t)
        .ok()?
        .get("id")?
        .as_str()
        .map(str::to_string)
}

pub fn choose(data: &Path, id: &str) -> Res<()> {
    if find(data, id).is_none() {
        return Err(format!("немає моделі «{id}»"));
    }
    std::fs::create_dir_all(dir(data)).map_err(|e| e.to_string())?;
    std::fs::write(choice_path(data), json!({ "id": id }).to_string()).map_err(|e| e.to_string())
}

/// The model that is used: the chosen one, else the recommended one.
pub fn current(data: &Path, p: &Probe) -> Option<Model> {
    let models = all(data);
    let id = chosen(data)
        .filter(|id| models.iter().any(|m| &m.id == id))
        .or_else(|| recommend(&models, p))?;
    models.into_iter().find(|m| m.id == id)
}

/// Everything the window shows: each model with whether it fits, the recommended one and the chosen one.
pub fn options(data: &Path, p: &Probe) -> Value {
    let models = all(data);
    let rec = recommend(&models, p);
    let cur = current(data, p).map(|m| m.id);
    let list: Vec<Value> = models
        .iter()
        .map(|m| {
            let v = judge(m, p);
            json!({
                "id": m.id, "name": m.name, "note": m.note, "own": m.own, "repo": m.repo,
                "mb": m.download_mb(),
                "fit": v.fit.key(), "fit_uk": v.fit.uk(), "place": v.place,
                "hours_1000": (v.hours_per_1000() * 10.0).round() / 10.0,
                "recommended": rec.as_deref() == Some(m.id.as_str()),
                "current": cur.as_deref() == Some(m.id.as_str()),
                "installed": m.installed(data),
            })
        })
        .collect();
    json!({
        "models": list,
        "recommended": rec,
        "current": cur,
        "runtime": runtime_installed(data),
        "runtime_available": runtime_asset(p).is_some(),
    })
}

/// `owner/name` from what the user typed: the name itself or a link to the model's page.
pub fn parse_repo(input: &str) -> Option<String> {
    let mut s = input.trim().trim_end_matches('/');
    for pre in [
        "https://huggingface.co/",
        "http://huggingface.co/",
        "huggingface.co/",
        "hf.co/",
        "https://hf.co/",
    ] {
        if let Some(r) = s.strip_prefix(pre) {
            s = r;
        }
    }
    let mut parts = s.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let ok = |x: &str| {
        !x.is_empty()
            && x.len() <= 96
            && x.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    (ok(owner) && ok(name) && !owner.starts_with('.') && !name.starts_with('.'))
        .then(|| format!("{owner}/{name}"))
}

/// Preferred ways of making a model smaller, best first (the usual balance of size and quality first).
const MODEL_QUANTS: &[&str] = &[
    "Q4_K_M", "Q4_K_S", "IQ4_XS", "Q5_K_M", "Q4_0", "Q5_K_S", "Q6_K", "Q8_0",
];
const MMPROJ_QUANTS: &[&str] = &["Q8_0", "F16", "BF16", "F32"];

fn rank(name: &str, order: &[&str]) -> usize {
    let up = name.to_uppercase();
    order
        .iter()
        .position(|q| up.contains(q))
        .unwrap_or(order.len())
}

/// From a repository's file list (Hugging Face's tree: `path`, `size`, `lfs.size`), the model file and its
/// picture part, with sizes in MB. Split files (`-00001-of-00003`) are not taken.
pub fn pick_files(tree: &Value) -> Res<(String, u64, String, u64)> {
    let files: Vec<(String, u64)> = tree
        .as_array()
        .ok_or("Не вдалося прочитати список файлів моделі.")?
        .iter()
        .filter(|f| f.get("type").and_then(Value::as_str).unwrap_or("file") == "file")
        .filter_map(|f| {
            let path = f.get("path")?.as_str()?.to_string();
            let size = f
                .get("lfs")
                .and_then(|l| l.get("size"))
                .and_then(Value::as_u64)
                .or_else(|| f.get("size").and_then(Value::as_u64))
                .unwrap_or(0);
            Some((path, size))
        })
        .filter(|(p, _)| {
            p.to_lowercase().ends_with(".gguf") && !p.contains('/') && !p.contains("-of-0")
        })
        .collect();
    if files.is_empty() {
        return Err("У цієї моделі немає файлів GGUF, тож Скриня не вміє її запускати.".into());
    }
    let is_proj = |p: &str| p.to_lowercase().contains("mmproj");
    let proj = files
        .iter()
        .filter(|(p, _)| is_proj(p))
        .min_by_key(|(p, s)| (rank(p, MMPROJ_QUANTS), *s))
        .ok_or("Ця модель не бачить картинок: у неї немає файла для зображень (mmproj).")?;
    let model = files
        .iter()
        .filter(|(p, _)| !is_proj(p))
        .min_by_key(|(p, s)| (rank(p, MODEL_QUANTS), *s))
        .ok_or("У цієї моделі є лише файл для зображень, без самої моделі.")?;
    let mb = |b: u64| b.div_ceil(1024 * 1024).max(1);
    Ok((model.0.clone(), mb(model.1), proj.0.clone(), mb(proj.1)))
}

/// A model from its repository's file list, as the user's own.
pub fn own_model(repo: &str, tree: &Value) -> Res<Model> {
    let (model, model_mb, mmproj, mmproj_mb) = pick_files(tree)?;
    let name = repo
        .rsplit('/')
        .next()
        .unwrap_or(repo)
        .trim_end_matches("-GGUF")
        .trim_end_matches("-gguf");
    Ok(Model {
        id: format!("own:{}", repo.to_lowercase()),
        name: name.replace(['-', '_'], " "),
        repo: repo.to_string(),
        // a 4-bit model takes about 0.6 GB per billion parameters
        params: ((model_mb as f64 / 600.0) * 10.0).round() / 10.0,
        model,
        model_mb,
        mmproj,
        mmproj_mb,
        quality: 0,
        ukrainian: 0,
        note: "Додана тобою.".into(),
        own: true,
    })
}

/// Look the user's model up on Hugging Face: only its list of files is read.
pub fn lookup(input: &str) -> Res<Model> {
    let repo = parse_repo(input)
        .ok_or("Напиши назву моделі з Hugging Face, як-от Qwen/Qwen3-VL-8B-Instruct-GGUF.")?;
    let agent = ureq::AgentBuilder::new()
        .try_proxy_from_env(true)
        .timeout(Duration::from_secs(30))
        .user_agent("skrynia-setup")
        .build();
    let url = format!("{HF}/api/models/{repo}/tree/main");
    let tree: Value = match agent.get(&url).call() {
        Ok(r) => r
            .into_string()
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .ok_or("Не вдалося прочитати список файлів моделі.")?,
        Err(ureq::Error::Status(401 | 403 | 404, _)) => {
            return Err("Не знайшов такої моделі на Hugging Face. Перевір назву.".into())
        }
        Err(_) => {
            return Err(
                "Не вдалося з'єднатися з Hugging Face. Перевір інтернет і спробуй ще раз.".into(),
            )
        }
    };
    own_model(&repo, &tree)
}

/// The two files to download for `m`: where from, where to, about how many MB.
pub fn files(data: &Path, m: &Model) -> Vec<(String, PathBuf, u64)> {
    let to = m.folder(data);
    [(&m.model, m.model_mb), (&m.mmproj, m.mmproj_mb)]
        .into_iter()
        .map(|(f, mb)| (format!("{HF}/{}/resolve/main/{f}", m.repo), to.join(f), mb))
        .collect()
}

/// The runtime to download for this device: its address and about how many MB, or `None` where the
/// program has no tested build (for now: Windows on x86-64 only). A graphics card of its own gets the
/// Vulkan build, which runs on NVIDIA, AMD and Intel cards with their ordinary drivers; else the build
/// for the processor.
pub fn runtime_asset(p: &Probe) -> Option<(String, u64)> {
    if !cfg!(all(windows, target_arch = "x86_64")) {
        return None;
    }
    Some(runtime_url(p.best_gpu().is_some_and(|g| g.discrete())))
}

fn runtime_url(card: bool) -> (String, u64) {
    let (kind, mb) = if card { ("vulkan", 45) } else { ("cpu", 30) };
    (
        format!("https://github.com/ggml-org/llama.cpp/releases/download/{RUNTIME_BUILD}/llama-{RUNTIME_BUILD}-bin-win-{kind}-x64.zip"),
        mb,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrynia_device::probe::{Gpu, Vendor};

    fn pc(vram: u64, ram: u64) -> Probe {
        let mut p = Probe::from_json(&json!({}));
        p.ram_mb = ram;
        p.threads = 8;
        if vram > 0 {
            p.gpus = vec![Gpu {
                name: "NVIDIA GeForce GTX 1070".into(),
                vendor: Vendor::Nvidia,
                vram_mb: vram,
                compute: Some((6, 1)),
                driver: None,
            }];
        }
        p
    }

    #[test]
    fn the_catalog_reads() {
        let b = bundled();
        assert!(b.len() >= 5);
        assert!(b
            .iter()
            .all(|m| m.model_mb > 0 && m.mmproj_mb > 0 && m.quality > 0));
    }

    #[test]
    fn gtx_1070_gets_the_8b_model_and_12b_is_slow() {
        let p = pc(8192, 16384);
        let all = bundled();
        assert_eq!(recommend(&all, &p).as_deref(), Some("qwen3-vl-8b"));
        let g = all.iter().find(|m| m.id == "gemma-3-12b").unwrap();
        let v = judge(g, &p);
        assert_eq!((v.fit, v.place), (Fit::Slow, "mixed"));
        let q = all.iter().find(|m| m.id == "qwen3-vl-8b").unwrap();
        let v = judge(q, &p);
        assert_eq!(v.fit, Fit::Good);
        assert!(v.sec_per_photo > 8.0 && v.sec_per_photo < 20.0);
    }

    #[test]
    fn there_is_always_a_choice_on_a_weak_computer() {
        // no graphics card, 8 GB of memory: the quickest model that runs is offered
        let p = pc(0, 8192);
        let all = bundled();
        let id = recommend(&all, &p).unwrap();
        assert_eq!(id, "qwen3-vl-2b");
        assert_eq!(
            judge(all.iter().find(|m| m.id == id).unwrap(), &p).place,
            "cpu"
        );
        assert_eq!(
            judge(all.iter().find(|m| m.id == "gemma-3-12b").unwrap(), &p).fit,
            Fit::NoFit
        );
    }

    #[test]
    fn a_big_card_gets_the_best_ukrainian() {
        assert_eq!(
            recommend(&bundled(), &pc(16384, 32768)).as_deref(),
            Some("gemma-3-12b")
        );
    }

    #[test]
    fn names_are_read_from_what_the_user_types() {
        assert_eq!(
            parse_repo("Qwen/Qwen3-VL-8B-Instruct-GGUF").as_deref(),
            Some("Qwen/Qwen3-VL-8B-Instruct-GGUF")
        );
        assert_eq!(
            parse_repo("https://huggingface.co/ggml-org/gemma-3-4b-it-GGUF/tree/main").as_deref(),
            Some("ggml-org/gemma-3-4b-it-GGUF")
        );
        assert_eq!(parse_repo("gemma"), None);
        assert_eq!(parse_repo("a/b c"), None);
        assert_eq!(parse_repo("../etc/x"), None);
    }

    #[test]
    fn the_right_files_are_picked_from_a_repository() {
        let gb = 1024 * 1024 * 1024u64;
        let tree = json!([
            {"type": "file", "path": "README.md", "size": 100},
            {"type": "file", "path": "Model-F16.gguf", "size": 100, "lfs": {"size": 16 * gb}},
            {"type": "file", "path": "Model-Q8_0.gguf", "size": 100, "lfs": {"size": 8 * gb}},
            {"type": "file", "path": "Model-Q4_K_M.gguf", "size": 100, "lfs": {"size": 5 * gb}},
            {"type": "file", "path": "mmproj-Model-F16.gguf", "size": 100, "lfs": {"size": gb}},
            {"type": "file", "path": "mmproj-Model-Q8_0.gguf", "size": 100, "lfs": {"size": gb / 2}},
        ]);
        let m = own_model("someone/Model-GGUF", &tree).unwrap();
        assert_eq!(
            (m.model.as_str(), m.mmproj.as_str()),
            ("Model-Q4_K_M.gguf", "mmproj-Model-Q8_0.gguf")
        );
        assert_eq!(m.model_mb, 5 * 1024);
        assert!(m.own && m.params > 7.0 && m.params < 10.0);

        let no_eyes = json!([{"type": "file", "path": "Text-Q4_K_M.gguf", "size": 5}]);
        assert!(pick_files(&no_eyes).unwrap_err().contains("картинок"));
        assert!(
            pick_files(&json!([{"type": "file", "path": "model.safetensors"}]))
                .unwrap_err()
                .contains("GGUF")
        );
    }

    #[test]
    fn own_models_are_kept_and_chosen() {
        let d = tempfile::tempdir().unwrap();
        let tree = json!([
            {"type": "file", "path": "X-Q4_K_M.gguf", "lfs": {"size": 3u64 << 30}},
            {"type": "file", "path": "mmproj-X-f16.gguf", "lfs": {"size": 1u64 << 29}},
        ]);
        let m = own_model("me/X-GGUF", &tree).unwrap();
        add_own(d.path(), &m).unwrap();
        add_own(d.path(), &m).unwrap();
        assert_eq!(own(d.path()).len(), 1);
        assert!(all(d.path()).iter().any(|x| x.id == "own:me/x-gguf"));
        // the user's own model is never the one recommended, but can be chosen
        let p = pc(8192, 16384);
        assert_eq!(current(d.path(), &p).unwrap().id, "qwen3-vl-8b");
        choose(d.path(), "own:me/x-gguf").unwrap();
        assert_eq!(current(d.path(), &p).unwrap().id, "own:me/x-gguf");
        assert!(choose(d.path(), "nothing").is_err());
        let f = files(d.path(), &m);
        assert_eq!(
            f[0].0,
            "https://huggingface.co/me/X-GGUF/resolve/main/X-Q4_K_M.gguf"
        );
        assert!(f[0].1.starts_with(dir(d.path())));
        let o = options(d.path(), &p);
        assert_eq!(o["current"], "own:me/x-gguf");
        assert_eq!(o["recommended"], "qwen3-vl-8b");
    }

    #[test]
    fn runtime_address_is_the_pinned_build() {
        let (u, _) = runtime_url(true);
        assert!(u.ends_with(&format!(
            "{RUNTIME_BUILD}/llama-{RUNTIME_BUILD}-bin-win-vulkan-x64.zip"
        )));
        assert!(runtime_url(false).0.contains("-win-cpu-x64.zip"));
    }
}
