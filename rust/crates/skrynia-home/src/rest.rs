//! What moves in the background while the window works: the models and tools (one set for the device) and
//! the previews and video copies of a space. A file is copied under a temporary name, put in place, and
//! only then deleted from the space's folder, so a move cut off at any point goes on at the next start.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{json, Value};

use crate::{files, read_json, write_json, Home, Why, CACHE, DB, RESERVE, RESERVE_CACHE, SERVICE};

const MODELS: &str = "моделі";
const TOOLS: &str = "інструменти";
const DESCRIBE: &str = "describe";
/// Small files of the description models: the user's own list and his choice.
const LISTS: [&str; 2] = ["own.json", "choice.json"];

/// One thing moved whole: a model's folder, the llama folder, or one file of the tools.
struct Unit {
    rel: PathBuf,
    /// Files of one tool belong together (a program and its libraries); models stand alone.
    set: String,
}

/// Which tool a file of the tools' folder belongs to, and whether it is the tool itself (put in last, so
/// a tool never shows as installed before its libraries are there).
fn tool_of(name: &str) -> (String, bool) {
    let n = name.to_lowercase();
    if n.contains("onnxruntime") || n.starts_with("directml") {
        let main = ["onnxruntime.dll", "libonnxruntime.so", "libonnxruntime.dylib"].contains(&n.as_str());
        ("onnxruntime".into(), main)
    } else {
        ("ffmpeg".into(), n == "ffmpeg" || n == "ffmpeg.exe")
    }
}

fn kids(dir: &Path) -> Vec<(String, bool)> {
    let mut v: Vec<(String, bool)> = fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    (!name.ends_with(".part")).then_some((name, e.path().is_dir()))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The models and tools installed in a folder.
fn units(root: &Path) -> Vec<Unit> {
    let mut out = Vec::new();
    let mut last = Vec::new();
    for (name, is_dir) in kids(&root.join(TOOLS)) {
        let rel = Path::new(TOOLS).join(&name);
        if is_dir {
            out.push(Unit { set: format!("{TOOLS}/{name}"), rel });
        } else {
            let (set, main) = tool_of(&name);
            if main { &mut last } else { &mut out }.push(Unit { rel, set });
        }
    }
    out.append(&mut last);
    for (name, is_dir) in kids(&root.join(MODELS)) {
        let rel = Path::new(MODELS).join(&name);
        if name == DESCRIBE {
            for (model, is_dir) in kids(&root.join(&rel)) {
                if is_dir {
                    out.push(Unit { set: format!("{MODELS}/{DESCRIBE}/{model}"), rel: rel.join(model) });
                }
            }
        } else if is_dir {
            // a folder with nothing in it is not a model
            if !files::walk(&root.join(&rel)).is_empty() {
                out.push(Unit { set: format!("{MODELS}/{name}"), rel });
            }
        } else {
            out.push(Unit { set: format!("{MODELS}/{name}"), rel });
        }
    }
    out
}

/// The sets a folder has whole: a tool counts once the tool itself is there.
fn have(root: &Path) -> HashSet<String> {
    units(root)
        .into_iter()
        .filter(|u| {
            let name = u.rel.file_name().unwrap_or_default().to_string_lossy().to_string();
            let loose = u.rel.parent() == Some(Path::new(TOOLS)) && root.join(&u.rel).is_file();
            !loose || tool_of(&name).1
        })
        .map(|u| u.set)
        .collect()
}

/// Where models are read from for a space: the device's folder, unless the space still has some that the
/// device lacks (they have not been moved yet, or there was no room).
pub(crate) fn tools_of(space: &Path, home: &Home) -> PathBuf {
    let there = have(home.dir());
    if have(space).iter().all(|s| there.contains(s)) {
        home.dir().to_path_buf()
    } else {
        space.to_path_buf()
    }
}

/// Copy a file or a whole folder under a temporary name and put it in place.
fn bring(from: &Path, to: &Path, step: &mut dyn FnMut(u64) -> bool) -> Result<(), Why> {
    let tmp = files::part(to);
    if tmp.is_dir() {
        fs::remove_dir_all(&tmp)?;
    }
    for f in files::walk(from) {
        let rel = f.strip_prefix(from).unwrap_or(Path::new(""));
        let t = if rel.as_os_str().is_empty() { tmp.clone() } else { tmp.join(rel) };
        if files::copy(&f, &t, step)?.is_none() {
            return Err(Why::Stopped);
        }
    }
    if let Some(d) = to.parent() {
        fs::create_dir_all(d)?;
    }
    fs::rename(&tmp, to)?;
    Ok(())
}

/// Take the models and tools the space has and the device lacks. They stay in the space too (the window
/// may still be using them) until [`tidy_tools`]; on one disk they are simply renamed. `progress` gets
/// the bytes done and in all.
pub fn take_tools(
    space: &Path,
    home: &Home,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), Why> {
    if space == home.dir() {
        return Ok(());
    }
    let there = have(home.dir());
    let todo: Vec<Unit> = units(space).into_iter().filter(|u| !there.contains(&u.set)).collect();
    if !todo.is_empty() {
        let near = files::same_disk(&space.join(SERVICE), home.dir());
        let all: u64 = todo.iter().map(|u| files::size(&space.join(&u.rel))).sum();
        if !near {
            home.room(all, RESERVE).map_err(Why::NoRoom)?;
        }
        let mut done = 0;
        for u in &todo {
            let (from, to) = (space.join(&u.rel), home.dir().join(&u.rel));
            if to.exists() {
                // a library brought by a move that was cut off before the tool itself
                done += files::size(&from);
                continue;
            }
            if let Some(d) = to.parent() {
                fs::create_dir_all(d)?;
            }
            if near && fs::rename(&from, &to).is_ok() {
                done += files::size(&to);
                progress(done, all);
                continue;
            }
            bring(&from, &to, &mut |n| {
                done += n;
                progress(done, all);
                !stop.load(Ordering::Relaxed)
            })?;
        }
    }
    take_choices(space, home)
}

/// The user's own description models, his choice of one, and what he confirmed for this device.
fn take_choices(space: &Path, home: &Home) -> Result<(), Why> {
    let failed = Why::Failed;
    let list = |root: &Path, name: &str| root.join(MODELS).join(DESCRIBE).join(name);
    let (own, there) = (read_json(&list(space, LISTS[0])), list(home.dir(), LISTS[0]));
    if let Some(mine) = own["models"].as_array().filter(|a| !a.is_empty()) {
        let mut v = read_json(&there);
        let mut all: Vec<Value> = v["models"].as_array().cloned().unwrap_or_default();
        for m in mine {
            if !all.iter().any(|x| x["id"] == m["id"]) {
                all.push(m.clone());
            }
        }
        v["models"] = json!(all);
        write_json(&there, &v).map_err(failed)?;
    }
    let machine = skrynia_device::probe::machine_name();
    for (from, to) in [
        (list(space, LISTS[1]), list(home.dir(), LISTS[1])),
        (
            skrynia_device::state::device_file(space, &machine),
            skrynia_device::state::device_file(home.dir(), &machine),
        ),
    ] {
        if from.is_file() && !to.exists() {
            bring(&from, &to, &mut |_| true)?;
        }
    }
    Ok(())
}

/// Delete from the space the models and tools the device has byte for byte (what a running program still
/// holds waits for the next start), and the folders left empty. A different model stays, untouched.
pub fn tidy_tools(space: &Path, home: &Home) {
    if space == home.dir() {
        return;
    }
    for u in units(space) {
        let (from, there) = (space.join(&u.rel), home.dir().join(&u.rel));
        if there.exists() && files::all_in(&from, &there) {
            let _ = if from.is_dir() { fs::remove_dir_all(&from) } else { fs::remove_file(&from) };
        }
    }
    let machine = skrynia_device::probe::machine_name();
    let mut small: Vec<(PathBuf, PathBuf)> = LISTS
        .iter()
        .map(|n| Path::new(MODELS).join(DESCRIBE).join(n))
        .map(|rel| (space.join(&rel), home.dir().join(&rel)))
        .collect();
    small.push((
        skrynia_device::state::device_file(space, &machine),
        skrynia_device::state::device_file(home.dir(), &machine),
    ));
    for (from, there) in small {
        if from.is_file() && there.is_file() {
            let _ = fs::remove_file(from);
        }
    }
    // what an install that was stopped left
    let _ = fs::remove_dir_all(space.join(SERVICE).join("завантаження"));
    for d in [space.join(TOOLS), space.join(MODELS), skrynia_device::state::device_dir(space)] {
        files::remove_empty(&d);
    }
}

/// Move the previews, the video copies and the database copies made before an upgrade out of the space.
/// Until a file is moved it is read from the old place. `progress` gets the files done and in all.
pub fn take_cache(
    space: &Path,
    store: &Path,
    home: &Home,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<(), Why> {
    if space == store {
        return Ok(());
    }
    let near = files::same_disk(&space.join(SERVICE), store);
    let old: Vec<PathBuf> = kids(space)
        .into_iter()
        .filter(|(n, d)| !d && n.starts_with("skrynia-before-schema-") && n.ends_with(".sqlite"))
        .map(|(n, _)| PathBuf::from(n))
        .collect();
    let cache = space.join(CACHE);
    if near && cache.is_dir() && !store.join(CACHE).exists() && fs::rename(&cache, store.join(CACHE)).is_ok() {
        // all of it at once
    }
    let mut list = old;
    list.extend(files::walk(&cache).iter().filter_map(|f| f.strip_prefix(space).ok().map(Path::to_path_buf)));
    if list.is_empty() {
        files::remove_empty(&cache);
        return Ok(());
    }
    if !near {
        let all = list.iter().filter_map(|r| fs::metadata(space.join(r)).ok()).map(|m| m.len()).sum();
        home.room(all, RESERVE_CACHE).map_err(Why::NoRoom)?;
    }
    let n = list.len();
    for (i, rel) in list.iter().enumerate() {
        if stop.load(Ordering::Relaxed) {
            return Err(Why::Stopped);
        }
        let (from, to) = (space.join(rel), store.join(rel));
        let len = |p: &Path| fs::metadata(p).ok().map(|m| m.len());
        // a preview made anew on the device wins; the old one is not needed
        if !to.is_file() || len(&to) == Some(0) {
            if let Some(d) = to.parent() {
                fs::create_dir_all(d)?;
            }
            if !(near && fs::rename(&from, &to).is_ok()) {
                bring(&from, &to, &mut |_| !stop.load(Ordering::Relaxed))?;
            }
        }
        if from.exists() {
            fs::remove_file(&from)?;
        }
        progress(i + 1, n);
    }
    files::remove_empty(&cache);
    Ok(())
}

/// Whether the space still has previews of the older layout.
pub fn has_old_cache(space: &Path, store: &Path) -> bool {
    space != store && space.join(CACHE).is_dir() && store.join(DB).is_file()
}
