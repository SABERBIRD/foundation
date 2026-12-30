//! The Скриня window: a thin Tauri shell over `skrynia-app-core`. Every command runs off the window's
//! thread (the interface never waits on the core), long work reports through events:
//!
//! - `work`: the background work's progress (reading files, text, faces, speech, video copies);
//! - `import`: how far an import got, then its result;
//! - `device`: the step of the device speed test in hand;
//! - `place`: a space's data moving to this device (its database while it opens, then models and previews);
//! - `to_root`: how far moving the old year/month folders to the archive's top got, then its result;
//! - `dictation`: drafts and finished phrases while the user speaks (also while telling a story about an
//!   import batch, which `story_stop` keeps as its own note).
//!
//! The data folder is the user's choice, remembered in the app's own settings file.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use skrynia_app_core::dictate::{self, Session};
use skrynia_app_core::place::{self, Keeper};
use skrynia_app_core::work::Work;
use skrynia_app_core::{browse, device, install, many, pages, people, power, slices, story, Core};
use skrynia_home::Home;
use tauri::{AppHandle, Emitter, Manager, State};

type Res<T> = Result<T, String>;

struct Opened {
    core: Arc<Core>,
    work: Work,
    /// Keeps the copy of what he entered in the space's folder; brings it up to date when dropped.
    keeper: Keeper,
    /// What is left of the older layout moves to the device until this says stop.
    mover: Arc<AtomicBool>,
    /// Its models are on their way: the background work waits, so nothing holds the old files.
    moving: bool,
}

impl Drop for Opened {
    fn drop(&mut self) {
        self.mover.store(true, Ordering::Relaxed);
    }
}

/// «Усі сховища»: where search covers every space (docs/decisions.md, "Several spaces in one window").
const ALL: &str = "*";

/// One space in the window: its data folder (`key`, as shown), a number that tags its ids for the
/// window ([`many::tag`]), and its open archive with its background work, or why it cannot be opened now.
struct Space {
    num: u32,
    key: String,
    opened: Option<Opened>,
    error: Option<String>,
}

/// The spaces of the window, which one he is in, and whose background work has its turn.
#[derive(Default)]
struct Spaces {
    list: Vec<Space>,
    /// The space he is in, or [`ALL`].
    now: String,
    /// The last space he was in (what a page that has no answer over all spaces shows in «Усі сховища»).
    last: String,
    /// Spaces left out of the search over all spaces (a setting of the device).
    hidden: HashSet<String>,
    next: u32,
    /// Changes of the list itself, so the window reads its pages again ([`generation`]).
    epoch: u64,
    /// The space whose background work runs now; the others are held, so two spaces never load their
    /// models at once.
    turn: Option<String>,
    /// Spaces whose work found nothing left since they were last woken.
    rested: HashSet<String>,
}

impl Spaces {
    fn find(&self, key: &str) -> Option<&Space> {
        self.list.iter().find(|s| s.key == key)
    }

    /// The key of the space a call goes to: the one named, else the one he is in, else (in «Усі
    /// сховища») the last one he was in, else the first that is open.
    fn target(&self, space: &Option<String>) -> Option<&Space> {
        let named = space.as_deref().filter(|k| !k.is_empty() && *k != ALL);
        let open = |k: &str| self.find(k).filter(|s| s.opened.is_some());
        if let Some(k) = named {
            return open(k);
        }
        let here = if self.now == ALL { self.last.as_str() } else { self.now.as_str() };
        open(here).or_else(|| self.list.iter().find(|s| s.opened.is_some()))
    }

    /// The open spaces the search over all spaces covers, with their numbers.
    fn visible(&self) -> Vec<(u32, Arc<Core>)> {
        let mut v: Vec<(u32, Arc<Core>)> = self
            .list
            .iter()
            .filter(|s| !self.hidden.contains(&s.key))
            .filter_map(|s| s.opened.as_ref().map(|o| (s.num, Arc::clone(&o.core))))
            .collect();
        // every space left out: the one he was in last still answers, so the grid is never empty
        if v.is_empty() {
            if let Some(s) = self.target(&None) {
                v.push((s.num, Arc::clone(&s.opened.as_ref().unwrap().core)));
            }
        }
        v
    }

    /// Hold every work but the one whose turn it is.
    fn fix_turn(&mut self) {
        let open: Vec<String> = self
            .list
            .iter()
            .filter(|s| s.opened.is_some())
            .map(|s| s.key.clone())
            .collect();
        if self.turn.as_ref().is_none_or(|t| !open.contains(t)) {
            self.turn = self.target(&None).map(|s| s.key.clone());
        }
        for s in &self.list {
            if let Some(o) = &s.opened {
                o.work.hold(o.moving || self.turn.as_deref() != Some(s.key.as_str()));
            }
        }
    }

    /// The work of `key` found nothing left: the turn goes to the next space that may have work.
    fn rested(&mut self, key: &str) {
        self.rested.insert(key.to_string());
        if self.turn.as_deref() != Some(key) {
            return;
        }
        let n = self.list.len();
        let at = self.list.iter().position(|s| s.key == key).unwrap_or(0);
        let next = (1..n)
            .map(|i| &self.list[(at + i) % n])
            .find(|s| s.opened.is_some() && !self.rested.contains(&s.key))
            .map(|s| s.key.clone());
        if let Some(k) = next {
            self.turn = Some(k);
            self.fix_turn();
        }
    }

    /// New work in `key` (files added, a change of his): it gets the turn when the space holding it rests.
    fn woken(&mut self, key: &str) {
        self.rested.remove(key);
        if self.turn.as_ref().is_none_or(|t| self.rested.contains(t)) {
            self.turn = Some(key.to_string());
            self.fix_turn();
        }
        if let Some(o) = self.find(key).and_then(|s| s.opened.as_ref()) {
            o.work.wake();
        }
    }
}

#[derive(Default)]
struct App {
    spaces: Mutex<Spaces>,
    dictation: Mutex<Option<Session>>,
    /// The installs under way, each with its stop flag.
    installing: Mutex<std::collections::HashMap<String, Arc<AtomicBool>>>,
}

impl App {
    /// The archive of the space a call goes to ([`Spaces::target`]).
    fn core_in(&self, space: &Option<String>) -> Res<Arc<Core>> {
        self.spaces
            .lock()
            .unwrap()
            .target(space)
            .and_then(|s| s.opened.as_ref())
            .map(|o| Arc::clone(&o.core))
            .ok_or_else(|| "спершу відкрий архів".to_string())
    }

    /// The key of the space a call goes to.
    fn key_in(&self, space: &Option<String>) -> Option<String> {
        self.spaces.lock().unwrap().target(space).map(|s| s.key.clone())
    }

    /// Do something with the background work of the space a call goes to.
    fn work_of(&self, space: &Option<String>, f: impl FnOnce(&Work)) {
        if let Some(o) = self.spaces.lock().unwrap().target(space).and_then(|s| s.opened.as_ref()) {
            f(&o.work);
        }
    }

    /// Do something with the background work of every open space.
    fn each_work(&self, f: impl Fn(&Work)) {
        for s in &self.spaces.lock().unwrap().list {
            if let Some(o) = &s.opened {
                f(&o.work);
            }
        }
    }

    /// New work in the space a call went to.
    fn wake(&self, space: &Option<String>) {
        if let Some(k) = self.key_in(space) {
            self.spaces.lock().unwrap().woken(&k);
        }
    }

    /// Pages kept from before a change are read again (see [`touched`]).
    fn touch_in(&self, space: &Option<String>) {
        if let Ok(core) = self.core_in(space) {
            core.touch();
        }
    }

    /// The open spaces a call over all spaces covers, when the call is one (`space` is [`ALL`]).
    fn all_of(&self, space: &Option<String>) -> Option<Vec<(u32, Arc<Core>)>> {
        if space.as_deref() != Some(ALL) {
            return None;
        }
        let s = self.spaces.lock().unwrap();
        let v = s.visible();
        (!v.is_empty()).then_some(v)
    }
}

fn borrowed(v: &[(u32, Arc<Core>)]) -> Vec<(u32, &Core)> {
    v.iter().map(|(n, c)| (*n, c.as_ref())).collect()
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

/// The app's own data folder on this device: databases, previews, models (`skrynia-home`).
fn home(app: &AppHandle) -> Option<Home> {
    app.path().app_local_data_dir().ok().map(Home::at).or_else(Home::of_device)
}

/// The window may show files of the data folder, of its previews and of the originals (which a copy of the real archive
/// keeps elsewhere), and nothing else.
fn allow_files(app: &AppHandle, core: &Core) {
    let scope = app.asset_protocol_scope();
    let _ = scope.allow_directory(&core.data, true);
    let _ = scope.allow_directory(core.store.join(skrynia_home::CACHE), true);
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
    let now = state.spaces.lock().unwrap().now.clone();
    s["open"] = json!(Some(now).filter(|n| !n.is_empty()));
    Ok(s)
}

/// The spaces of this window, as the window shows them: each with its number (the tag of its ids), its
/// folder's name, its emoji, whether it is open and left out of the search over all spaces; which one he
/// is in (`now`, or `*` for «Усі сховища») and whether «Усі сховища» is on.
fn spaces_shown(app: &AppHandle, state: &App) -> Value {
    let s = state.spaces.lock().unwrap();
    let all_view = all_view_on(app);
    let list: Vec<Value> = s
        .list
        .iter()
        .map(|x| {
            json!({
                "key": x.key,
                "num": x.num,
                "name": Path::new(&x.key).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| x.key.clone()),
                "emoji": many::emoji(Path::new(&x.key)),
                "open": x.opened.is_some(),
                "error": x.error,
                "hidden": s.hidden.contains(&x.key),
                "turn": s.turn.as_deref() == Some(x.key.as_str()),
                "work_ok": work_ok(app, &x.key),
                "place": x.opened.as_ref().map(|o| o.core.place.shown()),
            })
        })
        .collect();
    json!({"now": s.now, "last": s.last, "all_view": all_view, "list": list})
}

fn all_view_on(app: &AppHandle) -> bool {
    read_settings(app)["all_view"].as_bool().unwrap_or(true)
}

/// Keep the list of spaces, the one he is in and the hidden ones in the device's settings.
fn keep_spaces(app: &AppHandle, state: &App) -> Res<()> {
    let (keys, now, hidden) = {
        let s = state.spaces.lock().unwrap();
        let keys: Vec<String> = s.list.iter().map(|x| x.key.clone()).collect();
        let mut hidden: Vec<String> = s.hidden.iter().cloned().collect();
        hidden.sort();
        (keys, s.now.clone(), hidden)
    };
    let mut st = read_settings(app);
    st["spaces"] = json!(keys);
    st["space_now"] = json!(now);
    st["hidden_from_all"] = json!(hidden);
    // the folder opened last, as before several spaces (an older window opens it alone)
    let real = if now == ALL { state.spaces.lock().unwrap().last.clone() } else { now };
    if !real.is_empty() {
        st["data"] = json!(real);
    }
    write_settings(app, &st)
}

/// The spaces kept in the device's settings (an older window kept only `data`, the archive open last).
fn kept_spaces(app: &AppHandle) -> Vec<String> {
    let s = read_settings(app);
    let mut keys: Vec<String> = s["spaces"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    if keys.is_empty() {
        if let Some(d) = s["data"].as_str() {
            keys.push(d.to_string());
        }
    }
    keys
}

/// Whether the user let the background work write to this archive (making it, picking its folder, or
/// pressing «Розбирати файли у фоні»).
fn work_ok(app: &AppHandle, key: &str) -> bool {
    read_settings(app)["work_ok"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(key)))
}

fn allow_work(app: &AppHandle, key: &str) -> Res<()> {
    let mut s = read_settings(app);
    let mut ok: Vec<Value> = s["work_ok"].as_array().cloned().unwrap_or_default();
    if !ok.iter().any(|v| v.as_str() == Some(key)) {
        ok.push(json!(key));
        s["work_ok"] = json!(ok);
        write_settings(app, &s)?;
    }
    Ok(())
}

/// Start an archive's background work, held until its turn ([`Spaces::fix_turn`]). Its notes go to the
/// window only while it has the turn, tagged with its space; when it rests the turn moves on.
fn start_work(app: &AppHandle, core: &Arc<Core>, key: &str, paused: bool) -> Work {
    let emitter = app.clone();
    let k = key.to_string();
    let work = Work::start_with(Arc::clone(core), paused, move |mut v| {
        let state = emitter.state::<App>();
        let mine = {
            let mut s = state.spaces.lock().unwrap();
            let mine = s.turn.as_deref() == Some(k.as_str()) || s.turn.is_none();
            // resting, or paused (a space not let in yet): the next space may work meanwhile
            if v["idle"] == true {
                s.rested(&k);
            }
            mine
        };
        if mine {
            v["space"] = json!(k);
            let _ = emitter.emit("work", v);
        }
    });
    work.hold(true);
    work
}

/// Open one space's archive (off the window's thread) and add it to the window, or note why it cannot be
/// opened now. Answers the space's key.
async fn add_space(app: &AppHandle, state: &App, path: PathBuf, create: bool) -> Res<String> {
    let key = path.display().to_string();
    if state.spaces.lock().unwrap().find(&key).is_some_and(|s| s.opened.is_some()) {
        return Ok(key);
    }
    let p = path.clone();
    let device = home(app).ok_or("немає місця для даних Скрині на цьому пристрої")?;
    let (h, teller, k) = (device.clone(), app.clone(), key.clone());
    let core = off(move || {
        // the database of an older layout moves first: the window says how far it is
        let mut last: Option<std::time::Instant> = None;
        let mut told = |done: u64, total: u64| {
            if done == total || last.is_none_or(|t| t.elapsed().as_millis() >= 200) {
                last = Some(std::time::Instant::now());
                let _ = teller.emit("place", json!({"key": k, "step": "db", "done": done, "total": total}));
            }
        };
        if create {
            Core::open_or_create_at(&p, &h, &mut told)
        } else {
            Core::open_at(&p, &h, &mut told)
        }
    })
    .await?;
    let core = Arc::new(core);
    allow_files(app, &core);
    if let Some(from) = &core.place.layout.moved_from {
        followed(app, state, &from.display().to_string(), &key)?;
    }
    let work = start_work(app, &core, &key, !work_ok(app, &key));
    let (teller, k) = (app.clone(), key.clone());
    let keeper = Keeper::start(Arc::clone(&core), device.clone(), move || {
        // on a thread of its own: closing the window holds the list of spaces while it waits for the keeper
        let (app, key) = (teller.clone(), k.clone());
        std::thread::spawn(move || app.state::<App>().inner().spaces.lock().unwrap().woken(&key));
    });
    let mover = Arc::new(AtomicBool::new(false));
    let opened = Some(Opened { core: Arc::clone(&core), work, keeper, mover: Arc::clone(&mover), moving: true });
    let mut s = state.spaces.lock().unwrap();
    match s.list.iter_mut().find(|x| x.key == key) {
        Some(x) => {
            x.opened = opened;
            x.error = None;
        }
        None => {
            s.next += 1;
            let num = s.next;
            s.list.push(Space { num, key: key.clone(), opened, error: None });
        }
    }
    s.epoch += 1;
    s.fix_turn();
    drop(s);
    start_mover(app, &core, &key, device, mover);
    Ok(key)
}

/// The folder of a space has moved: its settings of this device follow, and its old row, which cannot be
/// opened any more, leaves the list.
fn followed(app: &AppHandle, state: &App, from: &str, key: &str) -> Res<()> {
    let mut st = read_settings(app);
    let into = st["new_files"][from].clone();
    if into.is_string() && st["new_files"][key].is_null() {
        st["new_files"][key] = into;
    }
    if let Some(ok) = st["work_ok"].as_array_mut() {
        let has = |ok: &[Value], k: &str| ok.iter().any(|v| v.as_str() == Some(k));
        if has(ok, from) && !has(ok, key) {
            ok.push(json!(key));
        }
    }
    write_settings(app, &st)?;
    let mut s = state.spaces.lock().unwrap();
    s.list.retain(|x| x.key != from || x.opened.is_some());
    if s.hidden.remove(from) {
        s.hidden.insert(key.to_string());
    }
    Ok(())
}

/// What is left of the older layout in a space's folder moves to this device, on its own thread.
fn start_mover(app: &AppHandle, core: &Arc<Core>, key: &str, home: Home, stop: Arc<AtomicBool>) {
    let (app, core, key) = (app.clone(), Arc::clone(core), key.to_string());
    std::thread::spawn(move || {
        let state = app.state::<App>();
        let told = || {
            let mut v = core.place.shown();
            v["key"] = json!(key);
            let _ = app.emit("place", v);
        };
        let settled = |changed: bool| {
            {
                let mut s = state.spaces.lock().unwrap();
                if let Some(o) = s.list.iter_mut().find(|x| x.key == key).and_then(|x| x.opened.as_mut()) {
                    o.moving = false;
                }
                s.fix_turn();
            }
            if changed {
                models_changed(&state);
            }
        };
        place::move_rest(&core, &home, &stop, &told, &settled);
    });
}

/// The models of this device changed: they are one set, so every space's work takes them and every space's
/// pages are read again.
fn models_changed(state: &App) {
    for s in &state.spaces.lock().unwrap().list {
        if let Some(o) = &s.opened {
            o.work.installed();
            o.work.reload_models();
            o.core.touch();
        }
    }
}

/// At the start: open every space kept in the device's settings. A space that cannot be opened now (a disk
/// that is not connected) stays in the list, grey, and is tried again at the next start.
#[tauri::command]
async fn open_spaces(app: AppHandle, state: State<'_, App>) -> Res<Value> {
    let keys = kept_spaces(&app);
    let st = read_settings(&app);
    for key in &keys {
        if let Err(e) = add_space(&app, &state, PathBuf::from(key), false).await {
            let mut s = state.spaces.lock().unwrap();
            if s.find(key).is_none() {
                s.next += 1;
                let num = s.next;
                s.list.push(Space { num, key: key.clone(), opened: None, error: Some(e) });
            }
        }
    }
    {
        let mut s = state.spaces.lock().unwrap();
        s.hidden = st["hidden_from_all"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let want = st["space_now"].as_str().unwrap_or_default().to_string();
        let first = s.list.iter().find(|x| x.opened.is_some()).map(|x| x.key.clone()).unwrap_or_default();
        let opened = |k: &str| s.find(k).is_some_and(|x| x.opened.is_some());
        let last = st["data"].as_str().filter(|k| opened(k)).map(str::to_string).unwrap_or_else(|| first.clone());
        let two = s.list.iter().filter(|x| x.opened.is_some()).count() >= 2;
        let now = if want == ALL && two && all_view_on(&app) {
            ALL.to_string()
        } else if opened(&want) {
            want
        } else {
            last.clone()
        };
        s.last = last;
        s.now = now;
        s.epoch += 1;
        s.turn = None;
        s.fix_turn();
    }
    Ok(spaces_shown(&app, &state))
}

#[tauri::command]
async fn spaces(app: AppHandle, state: State<'_, App>) -> Res<Value> {
    Ok(spaces_shown(&app, &state))
}

/// Move into a space (its key) or into «Усі сховища» (`*`).
#[tauri::command]
async fn space_go(app: AppHandle, state: State<'_, App>, key: String) -> Res<Value> {
    {
        let mut s = state.spaces.lock().unwrap();
        if key == ALL {
            if s.list.iter().filter(|x| x.opened.is_some()).count() < 2 {
                return Err("тут лише одне сховище".into());
            }
        } else if !s.find(&key).is_some_and(|x| x.opened.is_some()) {
            return Err("це сховище зараз недоступне".into());
        } else {
            s.last = key.clone();
        }
        s.now = key;
        s.epoch += 1;
    }
    keep_spaces(&app, &state)?;
    Ok(spaces_shown(&app, &state))
}

/// Close a space in this window only: its folder and its files stay as they are.
#[tauri::command]
async fn space_remove(app: AppHandle, state: State<'_, App>, key: String) -> Res<Value> {
    let gone = {
        let mut s = state.spaces.lock().unwrap();
        let at = s.list.iter().position(|x| x.key == key).ok_or("такого сховища немає")?;
        let gone = s.list.remove(at);
        s.hidden.remove(&key);
        s.rested.remove(&key);
        let first = s.list.iter().find(|x| x.opened.is_some()).map(|x| x.key.clone()).unwrap_or_default();
        if s.last == key {
            s.last = first.clone();
        }
        let two = s.list.iter().filter(|x| x.opened.is_some()).count() >= 2;
        if s.now == key || (s.now == ALL && !two) {
            s.now = s.last.clone();
        }
        if s.turn.as_deref() == Some(key.as_str()) {
            s.turn = None;
        }
        s.epoch += 1;
        s.fix_turn();
        gone
    };
    // its work stops after the file in hand, off the window's thread
    std::thread::spawn(move || drop(gone));
    keep_spaces(&app, &state)?;
    Ok(spaces_shown(&app, &state))
}

/// Keep a space's emoji in the space.
#[tauri::command]
async fn space_emoji(app: AppHandle, state: State<'_, App>, key: String, emoji: String) -> Res<Value> {
    let path = PathBuf::from(&key);
    off(move || many::set_emoji(&path, &emoji)).await?;
    state.spaces.lock().unwrap().epoch += 1;
    Ok(spaces_shown(&app, &state))
}

/// Leave a space out of the search over all spaces (`hidden`), or take it back in.
#[tauri::command]
async fn space_hide(app: AppHandle, state: State<'_, App>, key: String, hidden: bool) -> Res<Value> {
    {
        let mut s = state.spaces.lock().unwrap();
        if hidden {
            s.hidden.insert(key);
        } else {
            s.hidden.remove(&key);
        }
        s.epoch += 1;
    }
    keep_spaces(&app, &state)?;
    Ok(spaces_shown(&app, &state))
}

/// «Усі сховища» on or off (a setting of the device). Off while he is there: back to the last space.
#[tauri::command]
async fn all_view_set(app: AppHandle, state: State<'_, App>, on: bool) -> Res<Value> {
    let mut st = read_settings(&app);
    st["all_view"] = json!(on);
    write_settings(&app, &st)?;
    {
        let mut s = state.spaces.lock().unwrap();
        if !on && s.now == ALL {
            s.now = s.last.clone();
        }
        s.epoch += 1;
    }
    keep_spaces(&app, &state)?;
    Ok(spaces_shown(&app, &state))
}

/// Open the archive of a data folder (or make a new one there when `create`) and move into it. With other
/// spaces open, it joins them (docs/decisions.md, "Several spaces in one window: how it is built"). An
/// `emoji` chosen for it is kept in the space. Remembers the folder among the recent ones.
#[tauri::command]
async fn open_archive(
    app: AppHandle,
    state: State<'_, App>,
    data: String,
    create: bool,
    trust: Option<bool>,
    emoji: Option<String>,
) -> Res<Value> {
    let path = PathBuf::from(data.trim());
    if path.as_os_str().is_empty() {
        return Err("вкажи папку даних".into());
    }
    let shown = path.display().to_string();
    // An archive this window has not worked on before waits for the user's go, so nothing is written to
    // it until then. Making an archive, or picking a folder in the system dialog, is that go.
    if !work_ok(&app, &shown) && (create || trust == Some(true)) {
        allow_work(&app, &shown)?;
    }
    let key = add_space(&app, &state, path.clone(), create).await?;
    if let Some(e) = emoji.filter(|e| !e.trim().is_empty()) {
        let p = path.clone();
        off(move || many::set_emoji(&p, &e)).await?;
    }
    let core = {
        let mut s = state.spaces.lock().unwrap();
        s.now = key.clone();
        s.last = key.clone();
        s.epoch += 1;
        let core = s.find(&key).and_then(|x| x.opened.as_ref()).map(|o| Arc::clone(&o.core));
        core.ok_or("спершу відкрий архів")?
    };
    keep_spaces(&app, &state)?;
    let mut s = read_settings(&app);
    let mut recent: Vec<Value> = s["recent"].as_array().cloned().unwrap_or_default();
    recent.retain(|r| r.as_str() != Some(&shown));
    recent.insert(0, json!(shown));
    recent.truncate(8);
    s["recent"] = json!(recent);
    write_settings(&app, &s)?;
    let mut o = off(move || browse::overview(&core)).await?;
    o["work_ok"] = json!(work_ok(&app, &shown));
    o["spaces"] = spaces_shown(&app, &state);
    Ok(o)
}

/// Bring the archive of a data folder from schema 8 up to the current schema, when the user presses the
/// button: a full copy of the database is written next to it first.
#[tauri::command]
async fn upgrade_archive(app: AppHandle, data: String) -> Res<Value> {
    let path = PathBuf::from(data.trim());
    let home = home(&app);
    off(move || Core::upgrade(&path, home.as_ref())).await
}

/// Files in old year/month folders of an archive not opened yet (one of the previous schema): its
/// «Оновити» then moves them too.
#[tauri::command]
async fn old_folders(app: AppHandle, data: String) -> Res<usize> {
    let path = PathBuf::from(data.trim());
    let home = home(&app);
    off(move || Ok(Core::old_folders(&path, home.as_ref()))).await
}

/// The files still in the old year/month folders (see `Core::to_root_state`).
#[tauri::command]
async fn to_root_state(state: State<'_, App>, space: Option<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || core.to_root_state()).await
}

/// One press of «Перекласти»: the files of the old year/month folders go to the archive's top under
/// their own names. Answers at once; the move reports through `to_root` events. The background work is
/// held meanwhile (not paused for the user: it goes on as he left it afterwards). A second press while
/// it runs does nothing.
#[tauri::command]
async fn to_root_run(app: AppHandle, state: State<'_, App>, space: Option<String>) -> Res<()> {
    static MOVING: AtomicBool = AtomicBool::new(false);
    let core = state.core_in(&space)?;
    if MOVING.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    state.work_of(&space, |w| w.hold(true));
    std::thread::spawn(move || {
        let mut last: Option<std::time::Instant> = None;
        let done = core.to_root_run(|d, n| {
            // at most a few notes a second, and always the last one
            if d == n || last.is_none_or(|t| t.elapsed().as_millis() >= 250) {
                last = Some(std::time::Instant::now());
                let _ = app.emit("to_root", json!({"done": d, "total": n}));
            }
        });
        // the work goes on in its turn, as the user left it
        app.state::<App>().spaces.lock().unwrap().fix_turn();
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
async fn overview(state: State<'_, App>, space: Option<String>) -> Res<Value> {
    if let Some(all) = state.all_of(&space) {
        return off(move || many::overview(&borrowed(&all))).await;
    }
    let core = state.core_in(&space)?;
    off(move || browse::overview(&core)).await
}

#[tauri::command]
async fn search(state: State<'_, App>,
    space: Option<String>, words: String, limit: Option<usize>) -> Res<Vec<Value>> {
    let core = state.core_in(&space)?;
    off(move || browse::search(&core, &words, limit.unwrap_or(200))).await
}

/// One page of a search over the whole archive, with the number of all matching files.
#[tauri::command]
async fn search_page(
    state: State<'_, App>,
    space: Option<String>,
    words: String,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || browse::search_page(&core, &words, offset.unwrap_or(0), limit.unwrap_or(60))).await
}

#[tauri::command]
async fn file(state: State<'_, App>,
    space: Option<String>, id: String) -> Res<Value> {
    let core = state.core_in(&space)?;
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
    let s = state.spaces.lock().unwrap();
    let open: Vec<u64> = s.list.iter().filter_map(|x| x.opened.as_ref().map(|o| o.core.generation())).collect();
    (!open.is_empty()).then(|| open.iter().sum::<u64>() + s.epoch)
}

#[tauri::command]
async fn people_groups(state: State<'_, App>,
    space: Option<String>, faces: Option<usize>) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || people::groups(&core, faces.unwrap_or(12))).await
}

#[tauri::command]
async fn name_group(state: State<'_, App>,
    space: Option<String>, number: usize, name: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, people::name_group(&core, number, &name))).await
}

#[tauri::command]
async fn not_person(state: State<'_, App>,
    space: Option<String>, number: usize, position: usize) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, people::not_person(&core, number, position))).await
}

/// Import a folder in the background; `import` events tell how far it got and then the result.
#[tauri::command]
async fn import_folder(app: AppHandle, state: State<'_, App>,
    space: Option<String>, folder: String) -> Res<()> {
    let core = state.core_in(&space)?;
    let folder = PathBuf::from(folder.trim());
    let into = new_files_into(&app, &core);
    start_import(app, core, space.clone(), move |core, progress| {
        core.add_paths(std::slice::from_ref(&folder), &into, progress)
    });
    Ok(())
}

/// Import files and folders picked together (the «+» button's file dialog, or dropped on the window) as
/// one batch, in the background like a folder.
#[tauri::command]
async fn import_paths(app: AppHandle, state: State<'_, App>,
    space: Option<String>, paths: Vec<String>) -> Res<()> {
    let core = state.core_in(&space)?;
    let paths: Vec<PathBuf> = paths.iter().map(|p| PathBuf::from(p.trim())).collect();
    let into = new_files_into(&app, &core);
    start_import(app, core, space.clone(), move |core, progress| {
        core.add_paths(&paths, &into, progress)
    });
    Ok(())
}

/// Both files of a clash found while adding, for the question the window asks (the new file's picture is
/// let into the window's view for that).
#[tauri::command]
async fn import_question(app: AppHandle, state: State<'_, App>,
    space: Option<String>, question: Value) -> Res<Value> {
    let core = state.core_in(&space)?;
    if let Some(src) = question["source"].as_str() {
        let _ = app.asset_protocol_scope().allow_file(Path::new(src));
    }
    off(move || skrynia_app_core::conflicts::cards(&core, &question)).await
}

/// Do what the user chose for one clash: skip, replace, keep both, a copy, a link, or out of the bin.
#[tauri::command]
async fn import_answer(state: State<'_, App>,
    space: Option<String>, question: Value, choice: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || skrynia_app_core::conflicts::answer(&core, &question, &choice)).await
}

/// Take a copy or link the user made away from its folder; the file itself stays.
#[tauri::command]
async fn place_remove(state: State<'_, App>,
    space: Option<String>, place: String) -> Res<()> {
    let core = state.core_in(&space)?;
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
    space: Option<String>,
    folder: Option<String>,
) -> Res<String> {
    let core = state.core_in(&space)?;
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
async fn folder_list(state: State<'_, App>,
    space: Option<String>, dir: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || browse::folder(&core, &dir)).await
}

/// Run an import on its own thread; `import` events tell how far it got and then the result.
fn start_import(
    app: AppHandle,
    core: Arc<Core>,
    space: Option<String>,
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
        // new files: the work of their space reads them now
        app.state::<App>().wake(&space);
    });
}

/// Pause or go on. Going on also remembers that the user let the work write to this archive.
#[tauri::command]
async fn work_pause(app: AppHandle, state: State<'_, App>, pause: bool) -> Res<bool> {
    // one switch for the work of every space
    let keys: Vec<String> = {
        let s = state.spaces.lock().unwrap();
        if !s.list.iter().any(|x| x.opened.is_some()) {
            return Err("спершу відкрий архів".into());
        }
        s.list.iter().filter(|x| x.opened.is_some()).map(|x| x.key.clone()).collect()
    };
    state.each_work(|w| if pause { w.pause() } else { w.resume() });
    if pause {
        return Ok(true);
    }
    {
        let mut s = state.spaces.lock().unwrap();
        s.rested.clear();
        s.fix_turn();
    }
    for k in keys {
        allow_work(&app, &k)?;
    }
    Ok(false)
}

/// Try again now the steps whose model would not start (and queue what waits for them).
#[tauri::command]
async fn work_retry(state: State<'_, App>) -> Res<()> {
    state.each_work(|w| w.installed());
    Ok(())
}

/// The runtime library would not open: put it aside, so «Встановити» downloads it again.
#[tauri::command]
async fn runtime_aside(state: State<'_, App>, space: Option<String>) -> Res<()> {
    let core = state.core_in(&space)?;
    off(move || install::set_runtime_aside(&core.tools())).await
}

/// Start dictating from the microphone; `dictation` events carry the drafts and phrases.
#[tauri::command]
async fn dictate_start(
    app: AppHandle,
    state: State<'_, App>,
    space: Option<String>,
    language: Option<String>,
) -> Res<Value> {
    let core = state.core_in(&space)?;
    if state.dictation.lock().unwrap().is_some() {
        return Err("диктування вже йде".into());
    }
    let emitter = app.clone();
    let session = off(move || {
        Session::with_microphone(&core.tools(), language, move |v| {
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
async fn dictate_stop(state: State<'_, App>, space: Option<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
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
async fn dictate_rewrite(state: State<'_, App>,
    space: Option<String>, txt: String, was: String, text: String) -> Res<()> {
    let core = state.core_in(&space)?;
    off(move || {
        let voice = core.data.join(dictate::FOLDER);
        let notes = core.data.join(dictate::NOTES);
        dictate::rewrite(&[&voice, &notes], Path::new(&txt), &was, &text)
    })
    .await
}

/// Save a note the user typed (`<data>/Нотатки`); returns where it went.
#[tauri::command]
async fn note_save(state: State<'_, App>,
    space: Option<String>, text: String) -> Res<String> {
    let core = state.core_in(&space)?;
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
async fn note_put(state: State<'_, App>,
    space: Option<String>, txt: String, was: String, text: String) -> Res<bool> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, dictate::put_note(&core.data.join(dictate::NOTES), Path::new(&txt), &was, &text))).await
}

// ---- the review pages (the old app's menu): one command reads a page, one makes a change

#[tauri::command]
async fn page(state: State<'_, App>,
    space: Option<String>, name: String, args: Option<Value>) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || pages::page(&core, &name, &args.unwrap_or(Value::Null))).await
}

/// A change the user made; the background grouping then looks again (it only proposes).
#[tauri::command]
async fn act(state: State<'_, App>,
    space: Option<String>, name: String, args: Option<Value>) -> Res<Value> {
    let core = state.core_in(&space)?;
    let out = off(move || pages::act(&core, &name, &args.unwrap_or(Value::Null))).await?;
    state.wake(&space);
    Ok(out)
}

/// The setup step: copy a tool or a model the user downloaded into the data folder; the background work
/// then queues the files read before it. Nothing is fetched from the network.
#[tauri::command]
async fn setup_install(state: State<'_, App>,
    space: Option<String>, part: String, values: Option<Value>) -> Res<String> {
    let core = state.core_in(&space)?;
    let out =
        off(move || pages::setup_install(&core, &part, &values.unwrap_or(Value::Null))).await?;
    models_changed(&state);
    Ok(out)
}


// ---- what the archive can do, installed at one press (the explicit setup step)

/// Every feature with its state and download size.
/// Open a file of the archive in the program the computer opens it with (a sound or video the window
/// cannot play).
#[tauri::command]
async fn open_outside(state: State<'_, App>,
    space: Option<String>, id: String) -> Res<()> {
    let core = state.core_in(&space)?;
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
async fn features(state: State<'_, App>, space: Option<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || Ok(install::list(&core.tools()))).await
}

/// Install a feature: `install` events carry `{key, done, total}` bytes while it downloads. The
/// background work takes the new models at once.
#[tauri::command]
async fn feature_install(app: AppHandle, state: State<'_, App>,
    space: Option<String>, key: String) -> Res<Value> {
    let core = state.core_in(&space)?;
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
    models_changed(&state);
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
async fn describe_options(state: State<'_, App>, space: Option<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || skrynia_app_core::describe::options(&core)).await
}

/// The user picks the model that describes photos (installed with «Встановити» of «Опис фото»).
#[tauri::command]
async fn describe_choose(state: State<'_, App>,
    space: Option<String>, id: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, skrynia_app_core::describe::choose(&core, &id))).await
}

/// The user adds a model by its Hugging Face name: only its list of files is read; the error is a plain
/// sentence the window shows.
#[tauri::command]
async fn describe_add(state: State<'_, App>,
    space: Option<String>, name: String) -> Res<Value> {
    let core = state.core_in(&space)?;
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
async fn story_batches(state: State<'_, App>, space: Option<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
    // every import, so «Розповіді» can lay them out by years and months
    off(move || story::batches(&core, 2000)).await
}

#[tauri::command]
async fn story_batch_files(state: State<'_, App>,
    space: Option<String>, batch: i64) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || story::batch_files(&core, batch)).await
}

#[tauri::command]
async fn story_get(state: State<'_, App>,
    space: Option<String>, name: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || story::get(&core, &name)).await
}

/// A typed story about `batch`.
#[tauri::command]
async fn story_write(state: State<'_, App>,
    space: Option<String>, batch: Option<i64>, text: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, story::write(&core, batch, &text))).await
}

/// Stop the dictation started with `dictate_start` and keep it as the story of `batch`: the recording
/// as it is, the text cleaned. With no text yet the background work reads it first.
#[tauri::command]
async fn story_stop(state: State<'_, App>,
    space: Option<String>, batch: Option<i64>) -> Res<Value> {
    let core = state.core_in(&space)?;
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
    state.wake(&space);
    state.touch_in(&space);
    Ok(r)
}

#[tauri::command]
async fn story_edit(state: State<'_, App>,
    space: Option<String>, name: String, was: String, body: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, story::edit(&core, &name, &was, &body))).await
}

#[tauri::command]
async fn story_proposals(state: State<'_, App>,
    space: Option<String>, name: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || story::proposals(&core, &name)).await
}

/// «Так» on a card: only the ticked photos, only into this event.
#[tauri::command]
async fn story_accept(
    state: State<'_, App>,
    space: Option<String>,
    name: String,
    key: String,
    files: Vec<String>,
    event_name: String,
) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, story::accept(&core, &name, &key, &files, &event_name))).await
}

/// «Ні» on a card: not offered again for this story.
#[tauri::command]
async fn story_decline(state: State<'_, App>,
    space: Option<String>, name: String, key: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, story::decline(&core, &name, &key))).await
}

/// The power now and the setting «фонова робота й від батареї».
#[tauri::command]
async fn power_state(state: State<'_, App>, space: Option<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || power::state(&core)).await
}

#[tauri::command]
async fn power_set(state: State<'_, App>,
    space: Option<String>, on_battery: bool) -> Res<Value> {
    // a setting of the device: every open space takes it
    let cores: Vec<Arc<Core>> = {
        let s = state.spaces.lock().unwrap();
        s.list.iter().filter_map(|x| x.opened.as_ref().map(|o| Arc::clone(&o.core))).collect()
    };
    let core = state.core_in(&space)?;
    let r = off(move || {
        for c in cores.iter().filter(|c| !Arc::ptr_eq(c, &core)) {
            power::set(c, on_battery)?;
        }
        power::set(&core, on_battery)
    })
    .await?;
    state.each_work(|w| w.wake());
    for c in &state.spaces.lock().unwrap().list {
        if let Some(o) = &c.opened {
            o.core.touch();
        }
    }
    Ok(r)
}

/// The device check: what this device is, the last speed test, the proposal of models for each job and
/// what the user confirmed. Looking changes nothing.
#[tauri::command]
async fn device_status(state: State<'_, App>, space: Option<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || device::status(&core)).await
}

/// Run the speed test (a few seconds; `device` events name each step). The background work pauses for
/// it, so the numbers are this device's and not the queue's, and goes on afterwards as it was. Only the
/// proposal changes.
#[tauri::command]
async fn device_test(app: AppHandle, state: State<'_, App>, space: Option<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
    // every space's work pauses, so the numbers are this device's
    let paused_here: Vec<String> = {
        let s = state.spaces.lock().unwrap();
        s.list
            .iter()
            .filter_map(|x| x.opened.as_ref().filter(|o| !o.work.paused()).map(|o| (x, o)))
            .map(|(x, o)| {
                o.work.pause();
                x.key.clone()
            })
            .collect()
    };
    let r = off(move || {
        let stop = AtomicBool::new(false);
        device::test(&core, &stop, |step| {
            let _ = app.emit("device", json!({ "step": step }));
        })
    })
    .await;
    for k in paused_here {
        state.work_of(&Some(k), |w| w.resume());
    }
    r
}

/// The user accepts the proposal (for these jobs, or all); the background work reloads its models.
#[tauri::command]
async fn device_accept(state: State<'_, App>,
    space: Option<String>, jobs: Vec<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
    let r = off(move || device::accept(&core, &jobs)).await?;
    models_changed(&state);
    Ok(r)
}

/// The user's own choice for one job; the background work reloads its models.
#[tauri::command]
async fn device_choose(state: State<'_, App>,
    space: Option<String>, job: String, id: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    let r = off(move || device::choose(&core, &job, &id)).await?;
    models_changed(&state);
    Ok(r)
}

// ---- the label filter and slices (labels picked by name or alias; aliases live in the label notes)

#[tauri::command]
async fn label_suggest(
    state: State<'_, App>,
    space: Option<String>,
    text: String,
    branch: Option<String>,
    limit: Option<usize>,
) -> Res<Vec<Value>> {
    if let Some(all) = state.all_of(&space) {
        return off(move || many::suggest(&borrowed(&all), &text, branch.as_deref(), limit.unwrap_or(8))).await;
    }
    let core = state.core_in(&space)?;
    off(move || slices::suggest(&core, &text, branch.as_deref(), limit.unwrap_or(8))).await
}

#[tauri::command]
async fn labels_all(state: State<'_, App>, space: Option<String>) -> Res<Vec<Value>> {
    if let Some(all) = state.all_of(&space) {
        return off(move || many::labels(&borrowed(&all))).await;
    }
    let core = state.core_in(&space)?;
    off(move || slices::all(&core)).await
}

#[tauri::command]
async fn label_info(state: State<'_, App>,
    space: Option<String>, id: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || slices::label(&core, &id)).await
}

#[tauri::command]
async fn label_alias_add(state: State<'_, App>,
    space: Option<String>, id: String, alias: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, slices::add_alias(&core, &id, &alias))).await
}

#[tauri::command]
async fn label_twins(state: State<'_, App>, space: Option<String>) -> Res<Vec<Value>> {
    let core = state.core_in(&space)?;
    off(move || slices::twins(&core)).await
}

#[tauri::command]
async fn label_merge(state: State<'_, App>,
    space: Option<String>, ids: Vec<String>, name: Option<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, slices::merge(&core, &ids, name.as_deref()))).await
}

#[tauri::command]
async fn label_distinct(state: State<'_, App>,
    space: Option<String>, ids: Vec<String>) -> Res<()> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, slices::distinct(&core, &ids))).await
}

#[tauri::command]
async fn label_alias_remove(state: State<'_, App>,
    space: Option<String>, id: String, alias: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, slices::remove_alias(&core, &id, &alias))).await
}

#[tauri::command]
async fn filter_run(
    state: State<'_, App>,
    space: Option<String>,
    query: Value,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Res<Value> {
    if let Some(all) = state.all_of(&space) {
        return off(move || many::filter(&borrowed(&all), &query, limit.unwrap_or(300), offset.unwrap_or(0))).await;
    }
    let core = state.core_in(&space)?;
    off(move || slices::run(&core, &query, limit.unwrap_or(300), offset.unwrap_or(0))).await
}

#[tauri::command]
async fn slices_list(state: State<'_, App>, space: Option<String>) -> Res<Vec<Value>> {
    if let Some(all) = state.all_of(&space) {
        // the slices of every space, each leading back to its own space
        return off(move || {
            Ok(all
                .iter()
                .flat_map(|(num, c)| {
                    slices::list(c).into_iter().map(move |mut v| {
                        if let Some(f) = v["file"].as_str() {
                            v["file"] = json!(many::tagged(*num, f));
                        }
                        v
                    })
                })
                .collect())
        })
        .await;
    }
    let core = state.core_in(&space)?;
    off(move || Ok(slices::list(&core))).await
}

#[tauri::command]
async fn slice_open(state: State<'_, App>,
    space: Option<String>, file: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || slices::open(&core, &file)).await
}

#[tauri::command]
async fn slice_save(
    state: State<'_, App>,
    space: Option<String>,
    name: String,
    query: Value,
    over: Option<String>,
) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, slices::save(&core, &name, &query, over.as_deref()))).await
}

#[tauri::command]
async fn slice_rename(state: State<'_, App>,
    space: Option<String>, file: String, name: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || touched(&core, slices::rename(&core, &file, &name))).await
}

#[tauri::command]
async fn slice_delete(state: State<'_, App>,
    space: Option<String>, file: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || slices::delete(&core, &file)).await
}

#[tauri::command]
async fn slice_restore(state: State<'_, App>,
    space: Option<String>, kept: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || slices::restore(&core, &kept)).await
}

#[tauri::command]
async fn slice_put_back(state: State<'_, App>,
    space: Option<String>, file: String, text: String) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || slices::put_back(&core, &file, &text)).await
}

#[tauri::command]
async fn slices_warnings(state: State<'_, App>, space: Option<String>) -> Res<Value> {
    let core = state.core_in(&space)?;
    off(move || slices::warnings(&core)).await
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(App::default())
        .invoke_handler(tauri::generate_handler![
            settings,
            generation,
            open_spaces,
            spaces,
            space_go,
            space_remove,
            space_emoji,
            space_hide,
            all_view_set,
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
        .build(tauri::generate_context!())
        .expect("the window starts")
        .run(|app, event| match event {
            // he came back to the window: he may have changed something in the folder meanwhile
            tauri::RunEvent::WindowEvent { event: tauri::WindowEvent::Focused(true), .. } => {
                let s = app.state::<App>().inner().spaces.lock().unwrap();
                for ch in s.list.iter().filter_map(|x| x.opened.as_ref()?.core.changes()) {
                    ch.look_soon();
                }
            }
            // the window has closed: the last changes are written down in the spaces' journals first
            tauri::RunEvent::Exit => {
                let mut s = app.state::<App>().inner().spaces.lock().unwrap();
                for o in s.list.iter_mut().filter_map(|x| x.opened.as_mut()) {
                    o.mover.store(true, Ordering::Relaxed);
                    o.keeper.finish();
                }
            }
            _ => {}
        });
}
