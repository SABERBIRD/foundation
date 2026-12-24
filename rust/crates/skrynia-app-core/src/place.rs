//! A space's data on this device while the window works (docs/decisions.md, "The database, previews and
//! models live on the device"): what is left of the older layout moves out of the folder in the background
//! ([`move_rest`]), and the copy of what the user entered follows his changes into the space ([`Keeper`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use skrynia_home::{rest, saved, Home, Layout, Why};

use crate::Core;

/// One set of models for the device: whatever changes it goes one at a time.
static MODELS: Mutex<()> = Mutex::new(());

/// Stores whose previews are still (partly) in the space's folder: (store, space).
static OLD_CACHE: RwLock<Vec<(PathBuf, PathBuf)>> = RwLock::new(Vec::new());

/// The folder where a store's previews were before, while some are still there.
pub(crate) fn old_cache_of(store: &Path) -> Option<PathBuf> {
    OLD_CACHE.read().unwrap().iter().find(|(s, _)| s == store).map(|(_, old)| old.clone())
}

#[derive(Debug, Default, Clone)]
struct Now {
    /// What moves now: `models` or `cache`, with how much of it is done.
    step: Option<&'static str>,
    done: u64,
    total: u64,
    /// Bytes missing on the device's disk for what stayed in the folder.
    room: Option<u64>,
    /// The copy of his labels in the folder could not be brought up to date.
    copy_failed: bool,
}

/// Where a space's data was found and what is moving.
#[derive(Debug)]
pub struct Place {
    pub layout: Layout,
    now: Mutex<Now>,
}

impl Place {
    pub(crate) fn new(layout: Layout) -> Place {
        if rest::has_old_cache(&layout.space, &layout.store) {
            let mut old = OLD_CACHE.write().unwrap();
            old.retain(|(s, _)| *s != layout.store);
            old.push((layout.store.clone(), layout.space.clone()));
        }
        let room = match layout.stayed {
            Some(Why::NoRoom(n)) => Some(n),
            _ => None,
        };
        Place { layout, now: Mutex::new(Now { room, ..Now::default() }) }
    }

    /// Waits while models move to the device's folder, and keeps them from moving meanwhile.
    pub(crate) fn models_settled(&self) -> MutexGuard<'static, ()> {
        MODELS.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set(&self, f: impl FnOnce(&mut Now)) {
        f(&mut self.now.lock().unwrap());
    }

    /// For the window: `{step, done, total, room, copy_failed}`.
    pub fn shown(&self) -> Value {
        let n = self.now.lock().unwrap();
        json!({
            "step": n.step, "done": n.done, "total": n.total, "room_mb": n.room.map(|b| b.div_ceil(1 << 20)),
            "copy_failed": n.copy_failed,
        })
    }
}

/// Move the models and the previews out of the space's folder, as far as there is room. `told` is called
/// when what [`Place::shown`] says has changed (a few times a second at most), `models` once the models are
/// settled, wherever they are, with whether they are read from another folder now.
pub fn move_rest(core: &Core, home: &Home, stop: &AtomicBool, told: &dyn Fn(), models: &dyn Fn(bool)) {
    let space = core.data.as_path();
    let place = &core.place;
    let last = Mutex::new(None::<Instant>);
    let tell = |step: &'static str, done: u64, total: u64| {
        place.set(|n| (n.step, n.done, n.total) = (Some(step), done, total));
        let mut last = last.lock().unwrap();
        if last.is_none_or(|t| t.elapsed() > Duration::from_millis(500)) {
            *last = Some(Instant::now());
            told();
        }
    };
    let stayed = |what: &str, why: Why| match why {
        Why::NoRoom(n) => place.set(|s| s.room = Some(s.room.unwrap_or(0).max(n))),
        Why::Stopped => {}
        why => eprintln!("{what} лишаються в теці сховища: {why:?}"),
    };
    {
        let _one = place.models_settled();
        match rest::take_tools(space, home, stop, &mut |d, t| tell("models", d, t)) {
            Ok(()) => {
                let was = std::mem::replace(&mut *core.tools.write().unwrap(), home.dir().to_path_buf());
                core.touch();
                models(was != home.dir());
                rest::tidy_tools(space, home);
            }
            Err(why) => {
                stayed("моделі", why);
                models(false);
            }
        }
    }
    match rest::take_cache(space, &core.store, home, stop, &mut |d, t| tell("cache", d as u64, t as u64)) {
        Ok(()) => OLD_CACHE.write().unwrap().retain(|(s, _)| *s != core.store),
        Err(why) => stayed("прев'ю", why),
    }
    place.set(|n| n.step = None);
    told();
}

// ---------------------------------------------------------------- the copy of what he entered

/// How often the keeper looks whether something changed.
const LOOK: Duration = Duration::from_secs(10);
/// The shortest time between two copies while he works, and how many times longer than writing one it is at
/// least, so a large space on a slow disk is not written over and over. Once more when the space closes.
const PAUSE: Duration = Duration::from_secs(20);
const REST: u32 = 50;

/// Keeps the copy of what the user entered in the space's folder up to date, on its own thread.
pub struct Keeper {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl Keeper {
    /// Nothing to keep when the database itself is in the folder.
    pub fn start(core: Arc<Core>, home: Home) -> Keeper {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        if core.place.layout.id.is_none() {
            return Keeper { stop, thread: None };
        }
        let signal = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("skrynia-keeper".into())
            .spawn(move || {
                let mut seen = None;
                // when the next copy may be written
                let mut after: Option<Instant> = None;
                loop {
                    let done = {
                        let quit = signal.0.lock().unwrap();
                        // the first look comes at once
                        let wait = if seen.is_none() { Duration::ZERO } else { LOOK };
                        *signal.1.wait_timeout_while(quit, wait, |q| !*q).unwrap().0
                    };
                    let at = core.generation();
                    if done || (seen != Some(at) && after.is_none_or(|t| Instant::now() >= t)) {
                        seen = Some(at);
                        let began = Instant::now();
                        keep(&core, &home);
                        after = Some(Instant::now() + PAUSE.max(began.elapsed() * REST));
                    }
                    if done {
                        return;
                    }
                }
            })
            .expect("the keeper thread starts");
        Keeper { stop, thread: Some(thread) }
    }

    /// Bring the copy up to date and stop.
    pub fn finish(&mut self) {
        *self.stop.0.lock().unwrap() = true;
        self.stop.1.notify_all();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Write the copy when it is behind.
fn keep(core: &Core, home: &Home) {
    let layout = &core.place.layout;
    let r = match saved::behind(layout, home) {
        Ok(false) => return,
        Ok(true) => saved::write(layout, home),
        Err(e) => Err(e),
    };
    core.place.set(|n| n.copy_failed = r.is_err());
    if let Err(e) = &r {
        eprintln!("копія міток у теці сховища: {e}");
    }
}
