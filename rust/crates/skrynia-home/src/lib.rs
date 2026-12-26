//! Where a space's data lives on this device (docs/decisions.md, "The database, previews and models live on
//! the device: how it is built").
//!
//! The space is the user's folder. Outside it, in the app's own data folder ([`Home`]), are:
//!
//! - `spaces/<id>/`: the space's `skrynia.sqlite` and `кеш/` (previews, video copies);
//! - `моделі/`, `інструменти/`, `.skrynia/device/`: one set for every space on the device.
//!
//! [`settle`] finds a space's database by the id in its `.skrynia/space.json`, follows a folder that was
//! moved, gives a copy of a folder an id of its own, moves the database of an older layout out of the
//! folder ([`dbmove`]), and makes a database from the copy of what the user entered when this device has
//! none ([`saved`]). [`rest`] moves the models and the previews, which can take minutes, while the window
//! works. [`locate`] only looks and changes nothing (the command line).

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

pub mod dbmove;
pub mod files;
pub mod rest;
pub mod saved;

pub type Res<T> = Result<T, String>;

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The database's file name, in the space (older layout) and on the device.
pub const DB: &str = "skrynia.sqlite";
/// The folder of previews and video copies.
pub const CACHE: &str = "кеш";
/// The space's service folder, which travels with it.
pub const SERVICE: &str = ".skrynia";
/// The window's identifier (`tauri.conf.json`): the name of its data folder.
pub const APP: &str = "ua.skrynia.app";

/// Room that must stay free on the device's disk after the database, models and tools are moved.
pub const RESERVE: u64 = 1 << 30;
/// Room that must stay free after previews and video copies are moved.
pub const RESERVE_CACHE: u64 = 5 << 30;

/// The app's own data folder on this device.
#[derive(Debug, Clone)]
pub struct Home {
    dir: PathBuf,
    /// The free room to go by instead of the disk's (tests).
    free: Option<u64>,
}

impl Home {
    /// The folder the system gives the app for its data (`%LOCALAPPDATA%\ua.skrynia.app` on Windows).
    pub fn of_device() -> Option<Home> {
        Some(Home::at(dirs::data_local_dir()?.join(APP)))
    }

    pub fn at(dir: impl Into<PathBuf>) -> Home {
        Home { dir: dir.into(), free: None }
    }

    pub fn with_free(mut self, bytes: u64) -> Home {
        self.free = Some(bytes);
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where the database and the previews of a space live.
    pub fn store(&self, id: &str) -> PathBuf {
        self.dir.join("spaces").join(id)
    }

    /// Whether `need` bytes fit here with `reserve` left over; the bytes missing when not. A disk that
    /// does not say how much is free counts as having room (the copy then fails by itself).
    pub(crate) fn room(&self, need: u64, reserve: u64) -> Result<(), u64> {
        let free = self
            .free
            .or_else(|| skrynia_device::probe::disk_free(&self.dir).map(|mb| mb << 20));
        match free {
            Some(f) if f < need.saturating_add(reserve) => Err(need + reserve - f),
            _ => Ok(()),
        }
    }

    /// This device's own id, made once: it names the copy the device keeps in each space.
    fn device_id(&self) -> Res<String> {
        let p = self.dir.join("device.json");
        if let Some(id) = read_json(&p)["id"].as_str() {
            return Ok(id.to_string());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let mut v = read_json(&p);
        v["id"] = json!(id);
        write_json(&p, &v)?;
        Ok(id)
    }

    /// The id of this device's user, made once: the author of what is done here (docs/journal.md).
    pub fn user(&self) -> Res<String> {
        let p = self.dir.join("device.json");
        if let Some(u) = read_json(&p)["user"].as_str() {
            return Ok(u.to_string());
        }
        let u = uuid::Uuid::new_v4().to_string();
        self.know_user(&u)?;
        Ok(u)
    }

    /// The user whose space opened here first is this device's user, when it has none yet.
    pub fn know_user(&self, user: &str) -> Res<()> {
        let p = self.dir.join("device.json");
        let mut v = read_json(&p);
        if v["user"].is_string() {
            return Ok(());
        }
        v["user"] = json!(user);
        write_json(&p, &v)
    }
}

/// Where everything of one open space is.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The user's folder.
    pub space: PathBuf,
    /// The folder of the database and the previews.
    pub store: PathBuf,
    /// The folder the models, the tools and the device's choice are read from.
    pub tools: PathBuf,
    /// The space's id; `None` when everything is still inside the folder.
    pub id: Option<String>,
    /// The folder this space was in when this device saw it last, when it has moved since.
    pub moved_from: Option<PathBuf>,
    /// The database was made now from the copy kept in the space: its files are read again.
    pub restored: bool,
    /// The database was moved out of the folder now.
    pub fresh: bool,
    /// Why the database stayed in the folder this time.
    pub stayed: Option<Why>,
}

impl Layout {
    /// The older layout: everything inside the space's folder.
    pub fn inside(space: &Path) -> Layout {
        Layout {
            space: space.to_path_buf(),
            store: space.to_path_buf(),
            tools: space.to_path_buf(),
            id: None,
            moved_from: None,
            restored: false,
            fresh: false,
            stayed: None,
        }
    }

    pub fn db(&self) -> PathBuf {
        self.store.join(DB)
    }
}

/// Why something stayed in the space's folder.
#[derive(Debug, Clone, PartialEq)]
pub enum Why {
    /// So many bytes are missing on the device's disk.
    NoRoom(u64),
    /// Another program (an older window) holds it.
    Busy,
    Stopped,
    Failed(String),
}

impl From<std::io::Error> for Why {
    fn from(e: std::io::Error) -> Why {
        Why::Failed(e.to_string())
    }
}

// ---------------------------------------------------------------- small files

pub(crate) fn read_json(p: &Path) -> Value {
    std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// Written whole beside the old one and put in its place.
pub(crate) fn write_json(p: &Path, v: &Value) -> Res<()> {
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let tmp = p.with_extension("json.part");
    std::fs::write(&tmp, serde_json::to_string_pretty(v).map_err(err)?).map_err(err)?;
    std::fs::rename(&tmp, p).map_err(err)
}

fn space_file(space: &Path) -> PathBuf {
    space.join(SERVICE).join("space.json")
}

/// The space's id, kept in the space.
pub fn read_id(space: &Path) -> Option<String> {
    let v = read_json(&space_file(space));
    // only a real id names a folder on the device
    v["id"]
        .as_str()
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .map(|u| u.to_string())
}

fn write_id(space: &Path, id: &str) -> Res<()> {
    let p = space_file(space);
    let mut v = read_json(&p);
    v["id"] = json!(id);
    write_json(&p, &v)
}

fn record_file(store: &Path) -> PathBuf {
    store.join("space.json")
}

/// The folder where this device last saw the space of `store`.
fn seen_at(store: &Path) -> Option<PathBuf> {
    read_json(&record_file(store))["path"].as_str().map(PathBuf::from)
}

fn see(store: &Path, space: &Path) -> Res<()> {
    let p = record_file(store);
    let mut v = read_json(&p);
    v["path"] = json!(space.to_string_lossy());
    write_json(&p, &v)
}

// ---------------------------------------------------------------- is it the same folder

/// Whether two paths lead to one folder: the same path once links are followed, or a file written
/// through one is there through the other (a network name and a drive letter of one folder).
fn same_folder(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if let (Ok(x), Ok(y)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        if x == y {
            return true;
        }
    }
    let name = format!("same-{}", uuid::Uuid::new_v4().simple());
    let (here, there) = (a.join(SERVICE).join(&name), b.join(SERVICE).join(&name));
    if std::fs::write(&here, b"").is_err() {
        return false;
    }
    let same = there.is_file();
    let _ = std::fs::remove_file(&here);
    same
}

/// Whether a folder other than `space` still holds the space `id` at `seen`: then `space` is a copy.
fn is_copy(space: &Path, seen: &Path, id: &str) -> bool {
    seen.is_dir() && read_id(seen).as_deref() == Some(id) && !same_folder(space, seen)
}

/// The space whose database lists the files of this folder, when the folder lost its `.skrynia`: this
/// device saw a space at this very path and its first files are there.
fn known_by_path(space: &Path, home: &Home) -> Option<String> {
    let dirs = std::fs::read_dir(home.dir.join("spaces")).ok()?;
    dirs.flatten()
        .filter(|d| seen_at(&d.path()).is_some_and(|p| p == space))
        .filter(|d| dbmove::files_there(&d.path().join(DB)))
        .filter_map(|d| {
            uuid::Uuid::parse_str(&d.file_name().to_string_lossy())
                .ok()
                .map(|u| u.to_string())
        })
        .next()
}

// ---------------------------------------------------------------- finding and settling

/// Where a space's data is now, changing nothing; `None` when the folder has no archive this device knows.
pub fn locate(space: &Path, home: &Home) -> Option<Layout> {
    let inside = space.join(DB).is_file();
    if let Some(id) = read_id(space) {
        let store = home.store(&id);
        if store.join(DB).is_file() {
            let copy = seen_at(&store).is_some_and(|p| p != space && is_copy(space, &p, &id));
            if !copy {
                return Some(Layout {
                    store,
                    tools: rest::tools_of(space, home),
                    id: Some(id),
                    ..Layout::inside(space)
                });
            }
        }
    }
    inside.then(|| Layout {
        tools: rest::tools_of(space, home),
        ..Layout::inside(space)
    })
}

/// Making a database from the journals kept in a space (`skrynia-changes`, which this crate does not know).
pub trait Journals {
    /// Whether the space has journals, and whether one of them is whole; `None`: none.
    fn whole(&self, space: &Path) -> Option<bool>;
    /// Make the database at `db` from them.
    fn restore(&self, space: &Path, db: &Path) -> Res<()>;
}

/// [`settle_with`] for a space without journals.
pub fn settle(space: &Path, home: &Home, progress: &mut dyn FnMut(u64, u64)) -> Res<Option<Layout>> {
    settle_with(space, home, None, progress)
}

/// Bring a space to this device's layout and say where its data is; `None` when there is no archive here.
/// `progress` gets the bytes of the database done and in all.
///
/// A folder new to this device gets a database from its journals; from the copy of what the user entered
/// (kept before there were journals) when no journal was finished. Whatever stops the move of the database
/// leaves it in the folder, whole, and the space opens from there.
pub fn settle_with(
    space: &Path,
    home: &Home,
    journals: Option<&dyn Journals>,
    progress: &mut dyn FnMut(u64, u64),
) -> Res<Option<Layout>> {
    let mut id = read_id(space);
    let mut moved_from = None;
    let mut copy = false;
    if let Some(x) = &id {
        if let Some(seen) = seen_at(&home.store(x)).filter(|p| p != space) {
            if is_copy(space, &seen, x) {
                copy = true;
            } else if !same_folder(space, &seen) {
                moved_from = Some(seen);
            }
        }
    }
    let store_of = id.as_ref().filter(|_| !copy).map(|x| home.store(x));
    // reading the journals takes a while: only when this device has no database of the space
    let have = store_of.as_ref().is_some_and(|s| s.join(DB).is_file());
    let journal = journals.filter(|_| !have).and_then(|j| Some((j, j.whole(space)?)));
    let kept = saved::newest(space).filter(|_| !journal.as_ref().is_some_and(|j| j.1));
    let nothing = kept.is_none() && journal.is_none();
    let inside = dbmove::is_inside(space)
        || dbmove::cut_off(space, store_of.as_deref())
        || (nothing && dbmove::has_aside(space));
    if id.is_none() && !inside && nothing {
        id = known_by_path(space, home);
        if let Some(x) = &id {
            write_id(space, x)?;
        }
    }
    if copy || id.is_none() {
        if !inside && nothing {
            return Ok(None);
        }
        let new = uuid::Uuid::new_v4().to_string();
        if let Err(e) = write_id(space, &new) {
            // a folder nothing can be written to: as before, everything inside it
            return if inside {
                Ok(Some(Layout { stayed: Some(Why::Failed(e)), ..Layout::inside(space) }))
            } else {
                Err(e)
            };
        }
        id = Some(new);
        moved_from = None;
    }
    let id = id.expect("just made");
    let store = home.store(&id);
    let mut out = Layout {
        store: store.clone(),
        tools: rest::tools_of(space, home),
        id: Some(id),
        moved_from: moved_from.clone(),
        ..Layout::inside(space)
    };
    if !store.join(DB).is_file() {
        if inside {
            match dbmove::move_db(space, &store, home, progress) {
                Ok(dbmove::Moved::Yes) => out.fresh = true,
                // an older schema: brought up to date in the folder first, then moved
                Ok(dbmove::Moved::OtherSchema) => {
                    return Ok(Some(Layout { tools: out.tools, ..Layout::inside(space) }))
                }
                Err(why) => {
                    return Ok(Some(Layout {
                        tools: out.tools,
                        stayed: Some(why),
                        ..Layout::inside(space)
                    }))
                }
            }
        } else if let Some(file) = kept {
            saved::restore(&file, space, &store)?;
            out.restored = true;
        } else if let Some((j, _)) = journal {
            j.restore(space, &store.join(DB))?;
            out.restored = true;
        } else {
            return Ok(None);
        }
    }
    if let Some(from) = &moved_from {
        dbmove::follow(&out.db(), from, space)?;
    }
    if seen_at(&store).as_deref() != Some(space) {
        see(&store, space)?;
    }
    Ok(Some(out))
}

/// A place for a new space's database, made on the device; the space gets its id.
pub fn fresh(space: &Path, home: &Home) -> Res<Layout> {
    std::fs::create_dir_all(space).map_err(err)?;
    // an id left in the folder is kept unless this device has that space somewhere else
    let id = read_id(space)
        .filter(|x| !home.store(x).join(DB).exists())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    write_id(space, &id)?;
    let store = home.store(&id);
    see(&store, space)?;
    Ok(Layout {
        store,
        tools: rest::tools_of(space, home),
        id: Some(id),
        ..Layout::inside(space)
    })
}
