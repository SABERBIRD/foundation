//! The Скриня window: a thin Tauri shell over `skrynia-app-core`. Every command runs off the window's
//! thread (the interface never waits on the core), long work reports through events:
//!
//! - `work`: the background work's progress (reading files, text, faces, speech, video copies);
//! - `import`: how far an import got, then its result;
//! - `device`: the step of the device speed test in hand;
//! - `to_root`: how far moving the old year/month folders to the archive's top got, then its result;
//! - `dictation`: drafts and finished phrases while the user speaks (also while telling a story about an
//!   import batch, which `story_stop` keeps as its own note).
//!
//! The data folder is the user's choice, remembered in the app's own settings file.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use skrynia_app_core::dictate::{self, Session};
use skrynia_app_core::work::Work;
use skrynia_app_core::{browse, device, install, pages, people, power, slices, story, Core};
use tauri::{AppHandle, Emitter, Manager, State};

type Res<T> = Result<T, String>;

struct Opened {
    core: Arc<Core>,
    work: Work,
}

#[derive(Default)]
struct App {
    opened: Mutex<Option<Opened>>,
    dictation: Mutex<Option<Session>>,
    /// The installs under way, each with its stop flag.
    installing: Mutex<std::collections::HashMap<String, Arc<AtomicBool>>>,
}

impl App {
    fn core(&self) -> Res<Arc<Core>> {
        self.opened
            .lock()
            .unwrap()
            .as_ref()
            .map(|o| Arc::clone(&o.core))
            .ok_or_else(|| "спершу відкрий архів".to_string())
    }

    /// Pages kept from before a change are read again (see [`touched`]).
    fn touch(&self) {
        if let Ok(core) = self.core() {
            core.touch();
        }
    }
}

/// A change the user made through the window that may live outside the database (a label's note, a
/// slice, a story): pages kept from before it are read again ([`Core::touch`]).
fn touched<T>(core: &Core, r: Res<T>) -> Res<T> {
    core.touch();
    r
}

/// Run a call off the window's thread.
async fn off<T: Send + 'static>(f: impl FnOnce() -> Res<T> + Send + 'static) -> Res<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

fn settings_path(app: &AppHandle) -> Res<PathBuf> {
    Ok(app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("settings.json"))
}

fn read_settings(app: &AppHandle) -> Value {
    settings_path(app)
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}))
}

fn write_settings(app: &AppHandle, v: &Value) -> Res<()> {
    let p = settings_path(app)?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(p, serde_json::to_string_pretty(v).unwrap()).map_err(|e| e.to_string())
}

/// The window may show files of the data folder and of the originals (which a copy of the real archive
/// keeps elsewhere), and nothing else.
fn allow_files(app: &AppHandle, core: &Core) {
    let scope = app.asset_protocol_scope();
    let _ = scope.allow_directory(&core.data, true);
    if let Ok(con) = core.reader() {
        if let Ok(rows) = con.prepare("SELECT path FROM volumes").and_then(|mut st| {
            st.query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
        }) {
            for p in rows {
                let _ = scope.allow_directory(Path::new(&p), true);
            }
        }
    }
}

#[tauri::command]
async fn settings(app: AppHandle, state: State<'_, App>) -> Res<Value> {
    let mut s = read_settings(&app);
    s["open"] = json!(state.opened.lock().unwrap().as_ref().map(|o| o
        .core
        .data
        .display()
        .to_string()));
    Ok(s)
}

/// Open the archive of a data folder (or make a new one there when `create`), remember the folder, and
/// start the background work.
#[tauri::command]
async fn open_archive(
    app: AppHandle,
    state: State<'_, App>,
    data: String,
    create: bool,
    trust: Option<bool>,
) -> Res<Value> {
    let path = PathBuf::from(data.trim());
    if path.as_os_str().is_empty() {
        return Err("вкажи папку даних".into());
    }
    let p = path.clone();
    let core = off(move || {
        if create {
            Core::open_or_create(&p)
        } else {
            Core::open(&p)
        }
    })
    .await?;
    let core = Arc::new(core);
    allow_files(&app, &core);
    let shown = path.display().to_string();
    // An archive this window has not worked on before waits for the user's go, so nothing is written to
    // it until then. Making an archive, or picking a folder in the system dialog, is that go.
    let mut work_ok = read_settings(&app)["work_ok"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(&shown)));
    if !work_ok && (create || trust == Some(true)) {
        let mut s = read_settings(&app);
        let mut ok: Vec<Value> = s["work_ok"].as_array().cloned().unwrap_or_default();
        ok.push(json!(shown));
        s["work_ok"] = json!(ok);
        write_settings(&app, &s)?;
        work_ok = true;
    }
    let emitter = app.clone();
    let work = Work::start_with(Arc::clone(&core), !work_ok, move |v| {
        let _ = emitter.emit("work", v);
    });
    // the old archive's work stops after its file in hand (off the window's thread)
    let old = state.opened.lock().unwrap().replace(Opened {
        core: Arc::clone(&core),
        work,
    });
    if let Some(old) = old {
        std::thread::spawn(move || drop(old));
    }
    let mut s = read_settings(&app);
    let mut recent: Vec<Value> = s["recent"].as_array().cloned().unwrap_or_default();
    recent.retain(|r| r.as_str() != Some(&shown));
    recent.insert(0, json!(shown));
    recent.truncate(8);
    s["data"] = json!(shown);
    s["recent"] = json!(recent);
    write_settings(&app, &s)?;
    let mut o = off(move || browse::overview(&core)).await?;
    o["work_ok"] = json!(work_ok);
    Ok(o)
}

/// Bring the archive of a data folder from schema 8 up to the current schema, when the user presses the
/// button: a full copy of the database is written next to it first.
#[tauri::command]
async fn upgrade_archive(data: String) -> Res<Value> {
    let path = PathBuf::from(data.trim());
    off(move || Core::upgrade(&path)).await
}

/// Files in old year/month folders of an archive not opened yet (one of the previous schema): its
/// «Оновити» then moves them too.
#[tauri::command]
async fn old_folders(data: String) -> Res<usize> {
    let path = PathBuf::from(data.trim());
    off(move || Ok(Core::old_folders(&path))).await
}

/// The files still in the old year/month folders (see `Core::to_root_state`).
#[tauri::command]
async fn to_root_state(state: State<'_, App>) -> Res<Value> {
    let core = state.core()?;
    off(move || core.to_root_state()).await
}

/// One press of «Перекласти»: the files of the old year/month folders go to the archive's top under
/// their own names. Answers at once; the move reports through `to_root` events. The background work is
/// held meanwhile (not paused for the user: it goes on as he left it afterwards). A second press while
/// it runs does nothing.
#[tauri::command]
async fn to_root_run(app: AppHandle, state: State<'_, App>) -> Res<()> {
    static MOVING: AtomicBool = AtomicBool::new(false);
    let core = state.core()?;
    if MOVING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    if let Some(o) = state.opened.lock().unwrap().as_ref() {
        o.work.hold(true);
    }
    std::thread::spawn(move || {
        let mut last: Option<std::time::Instant> = None;
        let done = core.to_root_run(|d, n| {
            // at most a few notes a second, and always the last one
            if d == n || last.is_none_or(|t| t.elapsed().as_millis() >= 250) {
                last = Some(std::time::Instant::now());
                let _ = app.emit("to_root", json!({"done": d, "total": n}));
            }
        });
        if let Some(o) = app.state::<App>().opened.lock().unwrap().as_ref() {
            o.work.hold(false);
        }
        MOVING.store(false, Ordering::SeqCst);
        let _ = app.emit(
            "to_root",
            match done {
                Ok(v) => json!({"finished": v}),
                Err(e) => json!({"error": e}),
            },
        );
    });
    Ok(())
}

#[tauri::command]
async fn overview(state: State<'_, App>) -> Res<Value> {
    let core = state.core()?;
    off(move || browse::overview(&core)).await
}

#[tauri::command]
async fn search(state: State<'_, App>, words: String, limit: Option<usize>) -> Res<Vec<Value>> {
    let core = state.core()?;
    off(move || browse::search(&core, &words, limit.unwrap_or(200))).await
}

/// One page of a search over the whole archive, with the number of all matching files.
#[tauri::command]
async fn search_page(
    state: State<'_, App>,
    words: String,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Res<Value> {
    let core = state.core()?;
    off(move || browse::search_page(&core, &words, offset.unwrap_or(0), limit.unwrap_or(60))).await
}

#[tauri::command]
async fn file(state: State<'_, App>, id: String) -> Res<Value> {
    let core = state.core()?;
    off(move || {
        let f = browse::file(&core, &id)?;
        if f["play"]["waiting"] == true {
            browse::hurry_playback(&core, &id);
        }
        Ok(f)
    })
    .await
}

/// A number that changes whenever anything the window shows may have changed; the window asks for it
/// (it costs nothing) to know which of the pages it prepared are out of date.
#[tauri::command]
fn generation(state: State<'_, App>) -> Option<u64> {
    state.core().ok().map(|c| c.generation())
}

#[tauri::command]
async fn people_groups(state: State<'_, App>, faces: Option<usize>) -> Res<Value> {
    let core = state.core()?;
    off(move || people::groups(&core, faces.unwrap_or(12))).await
}

#[tauri::command]
async fn name_group(state: State<'_, App>, number: usize, name: String) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, people::name_group(&core, number, &name))).await
}

#[tauri::command]
async fn not_person(state: State<'_, App>, number: usize, position: usize) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, people::not_person(&core, number, position))).await
}

/// Import a folder in the background; `import` events tell how far it got and then the result.
#[tauri::command]
async fn import_folder(app: AppHandle, state: State<'_, App>, folder: String) -> Res<()> {
    let core = state.core()?;
    let folder = PathBuf::from(folder.trim());
    let into = new_files_into(&app, &core);
    start_import(app, core, move |core, progress| {
        core.add_paths(std::slice::from_ref(&folder), &into, progress)
    });
    Ok(())
}

/// Import files and folders picked together (the «+» button's file dialog, or dropped on the window) as
/// one batch, in the background like a folder.
#[tauri::command]
async fn import_paths(app: AppHandle, state: State<'_, App>, paths: Vec<String>) -> Res<()> {
    let core = state.core()?;
    let paths: Vec<PathBuf> = paths.iter().map(|p| PathBuf::from(p.trim())).collect();
    let into = new_files_into(&app, &core);
    start_import(app, core, move |core, progress| {
        core.add_paths(&paths, &into, progress)
    });
    Ok(())
}

/// Both files of a clash found while adding, for the question the window asks (the new file's picture is
/// let into the window's view for that).
#[tauri::command]
async fn import_question(app: AppHandle, state: State<'_, App>, question: Value) -> Res<Value> {
    let core = state.core()?;
    if let Some(src) = question["source"].as_str() {
        let _ = app.asset_protocol_scope().allow_file(Path::new(src));
    }
    off(move || skrynia_app_core::conflicts::cards(&core, &question)).await
}

/// Do what the user chose for one clash: skip, replace, keep both, a copy, a link, or out of the bin.
#[tauri::command]
async fn import_answer(state: State<'_, App>, question: Value, choice: String) -> Res<Value> {
    let core = state.core()?;
    off(move || skrynia_app_core::conflicts::answer(&core, &question, &choice)).await
}

/// Take a copy or link the user made away from its folder; the file itself stays.
#[tauri::command]
async fn place_remove(state: State<'_, App>, place: String) -> Res<()> {
    let core = state.core()?;
    off(move || skrynia_app_core::conflicts::remove_place(&core, &place)).await
}

/// The archive's folder new files go to (the user's choice in «Налаштування», kept per archive); its top
/// unless he chose another.
fn new_files_into(app: &AppHandle, core: &Core) -> String {
    read_settings(app)["new_files"][core.data.display().to_string()]
        .as_str()
        .unwrap_or("")
        .to_string()
}

/// Where new files go in this archive: read it, or (with `folder`) set it. `""` is the archive's top.
#[tauri::command]
async fn new_files_folder(
    app: AppHandle,
    state: State<'_, App>,
    folder: Option<String>,
) -> Res<String> {
    let core = state.core()?;
    if let Some(folder) = folder {
        let folder = browse::clean_folder(&folder)?;
        let mut s = read_settings(&app);
        if !s["new_files"].is_object() {
            s["new_files"] = json!({});
        }
        s["new_files"][core.data.display().to_string()] = json!(folder);
        write_settings(&app, &s)?;
    }
    Ok(new_files_into(&app, &core))
}

/// One folder of the archive as it lies on disk, for the tree at the left.
#[tauri::command]
async fn folder_list(state: State<'_, App>, dir: String) -> Res<Value> {
    let core = state.core()?;
    off(move || browse::folder(&core, &dir)).await
}

/// Run an import on its own thread; `import` events tell how far it got and then the result.
fn start_import(
    app: AppHandle,
    core: Arc<Core>,
    run: impl FnOnce(&Core, &mut dyn FnMut(usize, usize)) -> Res<Value> + Send + 'static,
) {
    std::thread::spawn(move || {
        let emitter = app.clone();
        let mut last = std::time::Instant::now();
        let mut progress = |done: usize, total: usize| {
            if done == 0 || done == total || last.elapsed().as_millis() > 300 {
                last = std::time::Instant::now();
                let _ = emitter.emit("import", json!({"done": done, "total": total}));
            }
        };
        let result = run(&core, &mut progress);
        let _ = app.emit(
            "import",
            match result {
                Ok(r) => json!({"finished": r}),
                Err(e) => json!({"error": e}),
            },
        );
        // new files: the work reads them now
        if let Some(o) = app.state::<App>().opened.lock().unwrap().as_ref() {
            o.work.wake();
        }
    });
}

/// Pause or go on. Going on also remembers that the user let the work write to this archive.
#[tauri::command]
async fn work_pause(app: AppHandle, state: State<'_, App>, pause: bool) -> Res<bool> {
    let data = {
        let opened = state.opened.lock().unwrap();
        let o = opened.as_ref().ok_or("спершу відкрий архів")?;
        if pause {
            o.work.pause();
        } else {
            o.work.resume();
        }
        if o.work.paused() {
            return Ok(true);
        }
        o.core.data.display().to_string()
    };
    let mut s = read_settings(&app);
    let mut ok: Vec<Value> = s["work_ok"].as_array().cloned().unwrap_or_default();
    if !ok.iter().any(|v| v.as_str() == Some(&data)) {
        ok.push(json!(data));
        s["work_ok"] = json!(ok);
        write_settings(&app, &s)?;
    }
    Ok(false)
}

/// Try again now the steps whose model would not start (and queue what waits for them).
#[tauri::command]
async fn work_retry(state: State<'_, App>) -> Res<()> {
    let opened = state.opened.lock().unwrap();
    let o = opened.as_ref().ok_or("спершу відкрий архів")?;
    o.work.installed();
    Ok(())
}

/// The runtime library would not open: put it aside, so «Встановити» downloads it again.
#[tauri::command]
async fn runtime_aside(state: State<'_, App>) -> Res<()> {
    let core = state.core()?;
    off(move || install::set_runtime_aside(&core.data)).await
}

/// Start dictating from the microphone; `dictation` events carry the drafts and phrases.
#[tauri::command]
async fn dictate_start(
    app: AppHandle,
    state: State<'_, App>,
    language: Option<String>,
) -> Res<Value> {
    let core = state.core()?;
    if state.dictation.lock().unwrap().is_some() {
        return Err("диктування вже йде".into());
    }
    let emitter = app.clone();
    let session = off(move || {
        Session::with_microphone(&core.data, language, move |v| {
            let _ = emitter.emit("dictation", v);
        })
    })
    .await?;
    *state.dictation.lock().unwrap() = Some(session);
    Ok(json!({"listening": true}))
}

/// The user picked the language while dictating (`None` or empty: let dictation find it); the phrase
/// being said is read again in it.
#[tauri::command]
fn dictate_language(state: State<'_, App>, language: Option<String>) -> Res<()> {
    match state.dictation.lock().unwrap().as_ref() {
        Some(session) => {
            session.set_language(language);
            Ok(())
        }
        None => Err("диктування не йде".into()),
    }
}

/// Stop dictating: the last phrase is finished, the recording and its text are saved.
#[tauri::command]
async fn dictate_stop(state: State<'_, App>) -> Res<Value> {
    let core = state.core()?;
    let session = state
        .dictation
        .lock()
        .unwrap()
        .take()
        .ok_or("диктування не йде")?;
    off(move || touched(&core, session.stop(Some(&core.data.join(dictate::FOLDER))))).await
}

/// Save the user's edits of a dictation's text over the text it was saved with.
#[tauri::command]
async fn dictate_rewrite(state: State<'_, App>, txt: String, text: String) -> Res<()> {
    let core = state.core()?;
    off(move || {
        let voice = core.data.join(dictate::FOLDER);
        let notes = core.data.join(dictate::NOTES);
        dictate::rewrite(&[&voice, &notes], Path::new(&txt), &text)
    })
    .await
}

/// Save a note the user typed (`<data>/Нотатки`); returns where it went.
#[tauri::command]
async fn note_save(state: State<'_, App>, text: String) -> Res<String> {
    let core = state.core()?;
    off(move || {
        let saved = dictate::save_note(&core.data.join(dictate::NOTES), &text)
            .map(|p| p.display().to_string());
        touched(&core, saved)
    })
    .await
}

/// Keep a typed note as it stands: written, or removed at once when left empty. Returns whether the
/// file is there.
#[tauri::command]
async fn note_put(state: State<'_, App>, txt: String, text: String) -> Res<bool> {
    let core = state.core()?;
    off(move || touched(&core, dictate::put_note(&core.data.join(dictate::NOTES), Path::new(&txt), &text))).await
}

// ---- the review pages (the old app's menu): one command reads a page, one makes a change

#[tauri::command]
async fn page(state: State<'_, App>, name: String, args: Option<Value>) -> Res<Value> {
    let core = state.core()?;
    off(move || pages::page(&core, &name, &args.unwrap_or(Value::Null))).await
}

/// A change the user made; the background grouping then looks again (it only proposes).
#[tauri::command]
async fn act(state: State<'_, App>, name: String, args: Option<Value>) -> Res<Value> {
    let core = state.core()?;
    let out = off(move || pages::act(&core, &name, &args.unwrap_or(Value::Null))).await?;
    if let Some(o) = state.opened.lock().unwrap().as_ref() {
        o.work.wake();
    }
    Ok(out)
}

/// The setup step: copy a tool or a model the user downloaded into the data folder; the background work
/// then queues the files read before it. Nothing is fetched from the network.
#[tauri::command]
async fn setup_install(state: State<'_, App>, part: String, values: Option<Value>) -> Res<String> {
    let core = state.core()?;
    let out =
        off(move || pages::setup_install(&core, &part, &values.unwrap_or(Value::Null))).await?;
    if let Some(o) = state.opened.lock().unwrap().as_ref() {
        o.work.installed();
    }
    state.touch();
    Ok(out)
}


// ---- what the archive can do, installed at one press (the explicit setup step)

/// Every feature with its state and download size.
/// Open a file of the archive in the program the computer opens it with (a sound or video the window
/// cannot play).
#[tauri::command]
async fn open_outside(state: State<'_, App>, id: String) -> Res<()> {
    let core = state.core()?;
    let path = off(move || {
        skrynia_app_core::browse::on_disk(&core, &id)
    })
    .await?;
    #[cfg(target_os = "windows")]
    let r = std::process::Command::new("explorer").arg(&path).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(&path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let r = std::process::Command::new("xdg-open").arg(&path).spawn();
    r.map(|_| ()).map_err(|e| {
        eprintln!("відкрити {}: {e}", path.display());
        "failed".to_string()
    })
}

#[tauri::command]
async fn features(state: State<'_, App>) -> Res<Value> {
    let core = state.core()?;
    off(move || Ok(install::list(&core.data))).await
}

/// Install a feature: `install` events carry `{key, done, total}` bytes while it downloads. The
/// background work takes the new models at once.
#[tauri::command]
async fn feature_install(app: AppHandle, state: State<'_, App>, key: String) -> Res<Value> {
    let core = state.core()?;
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut busy = state.installing.lock().unwrap();
        if busy.contains_key(&key) {
            return Err("уже встановлюється".into());
        }
        busy.insert(key.clone(), Arc::clone(&stop));
    }
    let k = key.clone();
    let emitter = app.clone();
    let r = off(move || {
        let mut last = std::time::Instant::now() - std::time::Duration::from_secs(1);
        install::install(&core, &k, &stop, &mut |done, total| {
            if last.elapsed().as_millis() >= 200 || done == total {
                last = std::time::Instant::now();
                let _ = emitter.emit("install", json!({ "key": k, "done": done, "total": total }));
            }
        })
    })
    .await;
    state.installing.lock().unwrap().remove(&key);
    state.touch();
    if let Some(o) = state.opened.lock().unwrap().as_ref() {
        o.work.installed();
        o.work.reload_models();
    }
    if let Err(e) = &r {
        // the details go to the log; the window says it in plain words
        eprintln!("встановлення «{key}»: {e}");
        if e == skrynia_setup::fetch::STOPPED {
            return Err("stopped".into());
        }
        return Err("failed".into());
    }
    r
}

/// The photo description models: each with whether it fits this computer, the recommended one and the one
/// in use. Nothing is downloaded.
#[tauri::command]
async fn describe_options(state: State<'_, App>) -> Res<Value> {
    let core = state.core()?;
    off(move || skrynia_app_core::describe::options(&core)).await
}

/// The user picks the model that describes photos (installed with «Встановити» of «Опис фото»).
#[tauri::command]
async fn describe_choose(state: State<'_, App>, id: String) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, skrynia_app_core::describe::choose(&core, &id))).await
}

/// The user adds a model by its Hugging Face name: only its list of files is read; the error is a plain
/// sentence the window shows.
#[tauri::command]
async fn describe_add(state: State<'_, App>, name: String) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, skrynia_app_core::describe::add(&core, &name))).await
}

/// Stop an install under way (what was downloaded of it is thrown away).
#[tauri::command]
async fn feature_stop(state: State<'_, App>, key: String) -> Res<()> {
    if let Some(s) = state.installing.lock().unwrap().get(&key) {
        s.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    Ok(())
}

// ---- stories: a spoken or typed story about an import batch, and the proposal cards it guides

#[tauri::command]
async fn story_batches(state: State<'_, App>) -> Res<Value> {
    let core = state.core()?;
    // every import, so «Розповіді» can lay them out by years and months
    off(move || story::batches(&core, 2000)).await
}

#[tauri::command]
async fn story_batch_files(state: State<'_, App>, batch: i64) -> Res<Value> {
    let core = state.core()?;
    off(move || story::batch_files(&core, batch)).await
}

#[tauri::command]
async fn story_get(state: State<'_, App>, name: String) -> Res<Value> {
    let core = state.core()?;
    off(move || story::get(&core, &name)).await
}

/// A typed story about `batch`.
#[tauri::command]
async fn story_write(state: State<'_, App>, batch: Option<i64>, text: String) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, story::write(&core, batch, &text))).await
}

/// Stop the dictation started with `dictate_start` and keep it as the story of `batch`: the recording
/// as it is, the text cleaned. With no text yet the background work reads it first.
#[tauri::command]
async fn story_stop(state: State<'_, App>, batch: Option<i64>) -> Res<Value> {
    let core = state.core()?;
    let session = state
        .dictation
        .lock()
        .unwrap()
        .take()
        .ok_or("диктування не йде")?;
    let r = off(move || {
        let done = session.finish();
        story::from_dictation(&core, batch, &done)
    })
    .await?;
    if let Some(o) = state.opened.lock().unwrap().as_ref() {
        o.work.wake();
    }
    state.touch();
    Ok(r)
}

#[tauri::command]
async fn story_edit(state: State<'_, App>, name: String, body: String) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, story::edit(&core, &name, &body))).await
}

#[tauri::command]
async fn story_proposals(state: State<'_, App>, name: String) -> Res<Value> {
    let core = state.core()?;
    off(move || story::proposals(&core, &name)).await
}

/// «Так» on a card: only the ticked photos, only into this event.
#[tauri::command]
async fn story_accept(
    state: State<'_, App>,
    name: String,
    key: String,
    files: Vec<String>,
    event_name: String,
) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, story::accept(&core, &name, &key, &files, &event_name))).await
}

/// «Ні» on a card: not offered again for this story.
#[tauri::command]
async fn story_decline(state: State<'_, App>, name: String, key: String) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, story::decline(&core, &name, &key))).await
}

/// The power now and the setting «фонова робота й від батареї».
#[tauri::command]
async fn power_state(state: State<'_, App>) -> Res<Value> {
    let core = state.core()?;
    off(move || power::state(&core)).await
}

#[tauri::command]
async fn power_set(state: State<'_, App>, on_battery: bool) -> Res<Value> {
    let core = state.core()?;
    let r = off(move || power::set(&core, on_battery)).await?;
    if let Some(o) = state.opened.lock().unwrap().as_ref() {
        o.work.wake();
    }
    state.touch();
    Ok(r)
}

/// The device check: what this device is, the last speed test, the proposal of models for each job and
/// what the user confirmed. Looking changes nothing.
#[tauri::command]
async fn device_status(state: State<'_, App>) -> Res<Value> {
    let core = state.core()?;
    off(move || device::status(&core)).await
}

/// Run the speed test (a few seconds; `device` events name each step). The background work pauses for
/// it, so the numbers are this device's and not the queue's, and goes on afterwards as it was. Only the
/// proposal changes.
#[tauri::command]
async fn device_test(app: AppHandle, state: State<'_, App>) -> Res<Value> {
    let core = state.core()?;
    let paused_here = {
        let opened = state.opened.lock().unwrap();
        match opened.as_ref() {
            Some(o) if !o.work.paused() => {
                o.work.pause();
                true
            }
            _ => false,
        }
    };
    let r = off(move || {
        let stop = AtomicBool::new(false);
        device::test(&core, &stop, |step| {
            let _ = app.emit("device", json!({ "step": step }));
        })
    })
    .await;
    if paused_here {
        if let Some(o) = state.opened.lock().unwrap().as_ref() {
            o.work.resume();
        }
    }
    r
}

/// The user accepts the proposal (for these jobs, or all); the background work reloads its models.
#[tauri::command]
async fn device_accept(state: State<'_, App>, jobs: Vec<String>) -> Res<Value> {
    let core = state.core()?;
    let r = off(move || device::accept(&core, &jobs)).await?;
    if let Some(o) = state.opened.lock().unwrap().as_ref() {
        o.work.reload_models();
    }
    state.touch();
    Ok(r)
}

/// The user's own choice for one job; the background work reloads its models.
#[tauri::command]
async fn device_choose(state: State<'_, App>, job: String, id: String) -> Res<Value> {
    let core = state.core()?;
    let r = off(move || device::choose(&core, &job, &id)).await?;
    if let Some(o) = state.opened.lock().unwrap().as_ref() {
        o.work.reload_models();
    }
    state.touch();
    Ok(r)
}

// ---- the label filter and slices (labels picked by name or alias; aliases live in the label notes)

#[tauri::command]
async fn label_suggest(
    state: State<'_, App>,
    text: String,
    branch: Option<String>,
    limit: Option<usize>,
) -> Res<Vec<Value>> {
    let core = state.core()?;
    off(move || slices::suggest(&core, &text, branch.as_deref(), limit.unwrap_or(8))).await
}

#[tauri::command]
async fn labels_all(state: State<'_, App>) -> Res<Vec<Value>> {
    let core = state.core()?;
    off(move || slices::all(&core)).await
}

#[tauri::command]
async fn label_info(state: State<'_, App>, id: String) -> Res<Value> {
    let core = state.core()?;
    off(move || slices::label(&core, &id)).await
}

#[tauri::command]
async fn label_alias_add(state: State<'_, App>, id: String, alias: String) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, slices::add_alias(&core, &id, &alias))).await
}

#[tauri::command]
async fn label_twins(state: State<'_, App>) -> Res<Vec<Value>> {
    let core = state.core()?;
    off(move || slices::twins(&core)).await
}

#[tauri::command]
async fn label_merge(state: State<'_, App>, ids: Vec<String>, name: Option<String>) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, slices::merge(&core, &ids, name.as_deref()))).await
}

#[tauri::command]
async fn label_distinct(state: State<'_, App>, ids: Vec<String>) -> Res<()> {
    let core = state.core()?;
    off(move || touched(&core, slices::distinct(&core, &ids))).await
}

#[tauri::command]
async fn label_alias_remove(state: State<'_, App>, id: String, alias: String) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, slices::remove_alias(&core, &id, &alias))).await
}

#[tauri::command]
async fn filter_run(
    state: State<'_, App>,
    query: Value,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Res<Value> {
    let core = state.core()?;
    off(move || slices::run(&core, &query, limit.unwrap_or(300), offset.unwrap_or(0))).await
}

#[tauri::command]
async fn slices_list(state: State<'_, App>) -> Res<Vec<Value>> {
    let core = state.core()?;
    off(move || Ok(slices::list(&core))).await
}

#[tauri::command]
async fn slice_open(state: State<'_, App>, file: String) -> Res<Value> {
    let core = state.core()?;
    off(move || slices::open(&core, &file)).await
}

#[tauri::command]
async fn slice_save(
    state: State<'_, App>,
    name: String,
    query: Value,
    over: Option<String>,
) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, slices::save(&core, &name, &query, over.as_deref()))).await
}

#[tauri::command]
async fn slice_rename(state: State<'_, App>, file: String, name: String) -> Res<Value> {
    let core = state.core()?;
    off(move || touched(&core, slices::rename(&core, &file, &name))).await
}

#[tauri::command]
async fn slice_delete(state: State<'_, App>, file: String) -> Res<Value> {
    let core = state.core()?;
    off(move || slices::delete(&core, &file)).await
}

#[tauri::command]
async fn slice_restore(state: State<'_, App>, kept: String) -> Res<Value> {
    let core = state.core()?;
    off(move || slices::restore(&core, &kept)).await
}

#[tauri::command]
async fn slice_put_back(state: State<'_, App>, file: String, text: String) -> Res<Value> {
    let core = state.core()?;
    off(move || slices::put_back(&core, &file, &text)).await
}

#[tauri::command]
async fn slices_warnings(state: State<'_, App>) -> Res<Value> {
    let core = state.core()?;
    off(move || slices::warnings(&core)).await
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(App::default())
        .invoke_handler(tauri::generate_handler![
            settings,
            generation,
            open_archive,
            upgrade_archive,
            old_folders,
            to_root_state,
            to_root_run,
            overview,
            search,
            search_page,
            file,
            people_groups,
            name_group,
            not_person,
            import_folder,
            import_paths,
            new_files_folder,
            folder_list,
            import_question,
            import_answer,
            place_remove,
            note_save,
            note_put,
            work_pause,
            dictate_start,
            dictate_language,
            dictate_stop,
            dictate_rewrite,
            label_suggest,
            labels_all,
            label_info,
            label_alias_add,
            label_alias_remove,
            label_twins,
            label_merge,
            label_distinct,
            filter_run,
            slices_list,
            slice_open,
            slice_save,
            slices_warnings,
            slice_rename,
            slice_delete,
            slice_restore,
            slice_put_back,
            story_batches,
            story_batch_files,
            story_get,
            story_write,
            story_stop,
            story_edit,
            story_proposals,
            story_accept,
            story_decline,
            power_state,
            power_set,
            page,
            act,
            setup_install,
            features,
            open_outside,
            feature_install,
            feature_stop,
            work_retry,
            runtime_aside,
            describe_options,
            describe_choose,
            describe_add,
            device_status,
            device_test,
            device_accept,
            device_choose
        ])
        .run(tauri::generate_context!())
        .expect("the window starts");
}
