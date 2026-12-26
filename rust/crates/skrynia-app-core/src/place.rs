//! A space's data on this device while the window works (docs/decisions.md, "The database, previews and
//! models live on the device"): what is left of the older layout moves out of the folder in the background
//! ([`move_rest`]), and the journal of changes is kept in the space ([`Keeper`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use skrynia_home::{rest, saved, Home, Layout, Why};

use crate::{err, Core, Res};

/// One set of models for the device: whatever changes it goes one at a time.
static MODELS: Mutex<()> = Mutex::new(());

/// A store whose previews are still (partly) in the space's folder.
struct OldCache {
    store: PathBuf,
    /// The store with every link on the way followed, as SQLite names an open database (on a Mac the folder for
    /// temporary files is such a link; a home folder on another disk often is one too).
    real: PathBuf,
    space: PathBuf,
}

static OLD_CACHE: RwLock<Vec<OldCache>> = RwLock::new(Vec::new());

/// The folder where a store's previews were before, while some are still there.
pub(crate) fn old_cache_of(store: &Path) -> Option<PathBuf> {
    OLD_CACHE.read().unwrap().iter().find(|o| o.store == store || o.real == store).map(|o| o.space.clone())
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
            old.retain(|o| o.store != layout.store);
            old.push(OldCache {
                store: layout.store.clone(),
                real: layout.store.canonicalize().unwrap_or_else(|_| layout.store.clone()),
                space: layout.space.clone(),
            });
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
        Ok(()) => OLD_CACHE.write().unwrap().retain(|o| o.store != core.store),
        Err(why) => stayed("прев'ю", why),
    }
    place.set(|n| n.step = None);
    told();
}

// ---------------------------------------------------------------- the journal, on its own thread

/// How often the keeper looks whether there is something to do.
const LOOK: Duration = Duration::from_secs(10);
/// The shortest time between two copies while he works, and how many times longer than writing one it is at
/// least, so a large space on a slow disk is not written over and over. Once more when the space closes.
const PAUSE: Duration = Duration::from_secs(20);
const REST: u32 = 50;
/// How long after a check that could not finish (a change came in between) it is tried again.
const AGAIN: Duration = Duration::from_secs(60);
/// How often it is looked whether something has to leave the bin.
const BIN: Duration = Duration::from_secs(300);

/// Keeps a space's journal (docs/journal.md) on its own thread: writes everything down once, puts the lines
/// into the space's folder, reads the journals of other devices, and looks at the folder for changes made
/// outside Скриня. Until the journal is proven whole, the copy of what the user entered is kept as before. The bin
/// empties itself here too ([`crate::emptying`]).
pub struct Keeper {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

type Signal = Arc<(Mutex<bool>, Condvar)>;

impl Keeper {
    /// `told` is called when files came, went or moved outside Скриня, so the background work reads what is new.
    pub fn start(core: Arc<Core>, home: Home, told: impl Fn() + Send + 'static) -> Keeper {
        let stop: Signal = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("skrynia-keeper".into())
            .spawn(move || Kept::new(&core, &home).run(&signal, &told))
            .expect("the keeper thread starts");
        Keeper { stop, thread: Some(thread) }
    }

    /// Write down the last changes and stop.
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

/// What the keeper's thread remembers.
struct Kept<'a> {
    core: &'a Core,
    home: &'a Home,
    /// Everything was looked through since the space opened.
    checked: bool,
    /// The journal was read back from its files as it is.
    proven: bool,
    /// Not before this: a check or a proof that did not come out.
    after: Option<Instant>,
    /// The copy: the generation it was made at, and when the next may be written.
    copied: Option<u64>,
    copy_after: Option<Instant>,
    /// When the bin is looked at next.
    bin_after: Option<Instant>,
}

impl<'a> Kept<'a> {
    fn new(core: &'a Core, home: &'a Home) -> Kept<'a> {
        Kept { core, home, checked: false, proven: false, after: None, copied: None, copy_after: None, bin_after: None }
    }

    fn run(&mut self, signal: &Signal, told: &dyn Fn()) {
        let stopped = || *signal.0.lock().unwrap();
        let mut first = true;
        loop {
            let done = {
                let quit = signal.0.lock().unwrap();
                // the first look comes at once
                let wait = if first { Duration::ZERO } else { LOOK };
                *signal.1.wait_timeout_while(quit, wait, |q| !*q).unwrap().0
            };
            if let Err(e) = self.step(done, &mut || !stopped(), told) {
                // a full disk, a folder that is not there now: the next step goes on from there
                eprintln!("журнал змін: {e}");
            }
            first = false;
            if done {
                return;
            }
        }
    }

    /// One look. `done`: the space closes, only what is quick and must not wait.
    fn step(&mut self, done: bool, go: &mut dyn FnMut() -> bool, told: &dyn Fn()) -> Res<()> {
        let Some(ch) = self.core.changes() else {
            // nothing to copy when the database itself is in the folder
            if self.core.place.layout.id.is_some() {
                self.copy(done);
            }
            if !done {
                self.bin(go);
            }
            return Ok(());
        };
        let writer = self.core.writer();
        let reader = self.core.reader()?;
        self.proven |= ch.proven(&reader);
        if done {
            skrynia_changes::notes::check(ch, writer).map_err(err)?;
            ch.push(writer).map_err(err)?;
            if !self.proven {
                self.copy(true);
            }
            return Ok(());
        }
        let due = self.after.is_none_or(|t| Instant::now() >= t);
        if (!self.checked || ch.needs_check()) && due {
            self.checked = ch.check(writer, go).map_err(err)?;
            self.after = (!self.checked).then(|| Instant::now() + AGAIN);
        } else {
            skrynia_changes::notes::check(ch, writer).map_err(err)?;
        }
        ch.push(writer).map_err(err)?;
        if self.checked {
            // another device's words are read only over everything of this one
            if ch.others(writer, go).map_err(err)? {
                ch.push(writer).map_err(err)?;
                told();
            }
            if ch.look_when_due(writer, go).map_err(err)?.is_some_and(|f| f.any()) {
                ch.push(writer).map_err(err)?;
                told();
            }
            if !self.proven && self.after.is_none_or(|t| Instant::now() >= t) {
                self.proven = ch.prove(writer).map_err(err)? == Some(true);
                self.after = (!self.proven).then(|| Instant::now() + AGAIN);
            }
            // only once every file is written down: what the journal has not seen is not erased
            self.bin(go);
        }
        if self.proven {
            // the journal stands for the copy
            saved::forget(&self.core.place.layout, self.home)?;
            self.core.place.set(|n| n.copy_failed = false);
        } else {
            self.copy(false);
        }
        Ok(())
    }

    /// Erase what has to leave the bin, when it is time to look.
    fn bin(&mut self, go: &mut dyn FnMut() -> bool) {
        if self.bin_after.is_some_and(|t| Instant::now() < t) {
            return;
        }
        self.bin_after = Some(Instant::now() + BIN);
        if let Err(e) = crate::emptying::empty(self.core, go) {
            // the journal and the rest go on; the next look tries again
            eprintln!("кошик: {e}");
        }
    }

    /// Bring the copy of what the user entered up to date, when it is time.
    fn copy(&mut self, now: bool) {
        let at = self.core.generation();
        if !now && (self.copied == Some(at) || self.copy_after.is_some_and(|t| Instant::now() < t)) {
            return;
        }
        self.copied = Some(at);
        let began = Instant::now();
        keep(self.core, self.home);
        self.copy_after = Some(Instant::now() + PAUSE.max(began.elapsed() * REST));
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
