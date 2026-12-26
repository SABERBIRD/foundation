//! Opening and creating an archive, and running writes in transactions.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use skrynia_labels::{name_key, tree};

use crate::{functions, labels, now, Error, Result};

/// The schema version this core reads and writes.
pub const SCHEMA_VERSION: i64 = 11;

/// The schema of a new archive, dumped from the Python code by `rust/tools/python_reference.py`.
pub const SCHEMA_SQL: &str = include_str!("../../../schema/v9.sql");

/// What schema 10 adds on top of [`SCHEMA_SQL`]: the user's own labels kept apart (`user_labels`).
pub const SCHEMA_10_SQL: &str = include_str!("../../../schema/v10.sql");

/// What schema 11 adds: the rest of what the user says kept apart (docs/layers.md).
pub const SCHEMA_11_SQL: &str = include_str!("../../../schema/v11.sql");

/// One archive database with its writing connection.
pub struct Archive {
    con: Connection,
    path: PathBuf,
}

/// Connection settings shared with the Python code (`db.connect`).
pub(crate) fn prepare(con: &Connection) -> Result<()> {
    functions::register(con)?;
    con.busy_timeout(Duration::from_secs(30))?;
    con.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
    con.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL;")?;
    Ok(())
}

/// Run `f` in one `BEGIN IMMEDIATE` transaction: commit if it returns `Ok`, roll back otherwise.
pub(crate) fn in_transaction<T>(
    con: &Connection,
    f: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    con.execute_batch("BEGIN IMMEDIATE")?;
    match f(con) {
        Ok(value) => match con.execute_batch("COMMIT") {
            Ok(()) => Ok(value),
            Err(e) => {
                let _ = con.execute_batch("ROLLBACK");
                Err(e.into())
            }
        },
        Err(e) => {
            if !con.is_autocommit() {
                con.execute_batch("ROLLBACK")?;
            }
            Err(e)
        }
    }
}

/// The schema version stored in an archive; 0 for a file without one.
pub fn schema_version(con: &Connection) -> Result<i64> {
    let has_meta: bool = con.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta')",
        [],
        |r| r.get(0),
    )?;
    if !has_meta {
        return Ok(0);
    }
    let value: Option<String> = con
        .query_row(
            "SELECT value FROM meta WHERE key='schema_version'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(value.and_then(|v| v.parse().ok()).unwrap_or(0))
}

impl Archive {
    /// Open an existing archive. Refuses any schema version but [`SCHEMA_VERSION`] and never changes the
    /// schema by itself: an archive of schema 8 is brought up only when the user asks
    /// ([`crate::upgrade::upgrade`], which copies the database first); older ones stay with the Python
    /// code (`migrate-labels`).
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let con = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_URI,
        )?;
        prepare(&con)?;
        let found = schema_version(&con)?;
        if found != SCHEMA_VERSION {
            return Err(Error::SchemaVersion {
                found,
                expected: SCHEMA_VERSION,
            });
        }
        Ok(Self { con, path })
    }

    /// Create a new, empty archive at `path`, which must not exist or must be empty.
    pub fn create(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        if path.exists() && std::fs::metadata(&path)?.len() > 0 {
            return Err(Error::NotEmpty(path));
        }
        let con = Connection::open(&path)?;
        prepare(&con)?;
        in_transaction(&con, |con| {
            // git on Windows may give the files Windows line ends; an archive is the same on every system
            con.execute_batch(&SCHEMA_SQL.replace("\r\n", "\n"))?;
            con.execute_batch(&SCHEMA_10_SQL.replace("\r\n", "\n"))?;
            con.execute_batch(&SCHEMA_11_SQL.replace("\r\n", "\n"))?;
            seed_slices(con)?;
            con.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES('schema_version', ?)",
                [SCHEMA_VERSION.to_string()],
            )?;
            Ok(())
        })?;
        Ok(Self { con, path })
    }

    /// Open a read-only connection to an archive. In WAL mode it never waits for the writer.
    pub fn reader(path: impl AsRef<Path>) -> Result<Connection> {
        let con = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_URI,
        )?;
        functions::register(&con)?;
        con.busy_timeout(Duration::from_secs(30))?;
        Ok(con)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The writing connection, for reads on the same thread.
    pub fn connection(&self) -> &Connection {
        &self.con
    }

    /// Run `f` in one write transaction.
    pub fn write<T>(&mut self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        in_transaction(&self.con, f)
    }

    /// The rows a new archive needs before first use (Python: `db.open_db`): the main node, the default
    /// volume for originals (its folder is created), the first user and that user's personal space.
    pub fn ensure_defaults(&mut self, default_volume: &Path) -> Result<()> {
        self.write(|con| {
            let any = |table: &str| -> Result<bool> {
                Ok(con.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table})"), [], |r| r.get(0))?)
            };
            if !any("nodes")? {
                con.execute("INSERT INTO nodes(name, is_main) VALUES('головний', 1)", [])?;
            }
            if !any("volumes")? {
                std::fs::create_dir_all(default_volume)?;
                con.execute(
                    "INSERT INTO volumes(node_id, name, path, kind) VALUES(1, 'Оригінали', ?, 'hdd')",
                    [default_volume.to_string_lossy()],
                )?;
            }
            if !any("users")? {
                con.execute("INSERT INTO users(name, role, created_at) VALUES('я', 'admin', ?)", [now()])?;
            }
            Ok(())
        })?;
        self.write(|con| labels::personal_space(con, 1).map(|_| ()))
    }

    pub(crate) fn into_connection(self) -> (Connection, PathBuf) {
        (self.con, self.path)
    }
}

/// The slices (branches) of the label tree in a new archive, in the order the Python code creates them
/// (`label_schema._project_links`).
fn seed_slices(con: &Connection) -> Result<()> {
    let mut anchors: Vec<(String, String)> = Vec::new();
    for name in tree::BRANCHES {
        let id = ensure_slice(con, name, None)?;
        anchors.push((name.to_owned(), id));
    }
    let mut groups: Vec<(&str, Option<&str>)> = tree::KIND_BRANCH
        .iter()
        .chain(tree::FACET_BRANCH.iter())
        .map(|(_, v)| *v)
        .collect();
    groups.sort_by(|a, b| (a.0, a.1.unwrap_or("")).cmp(&(b.0, b.1.unwrap_or(""))));
    groups.dedup();
    for (branch, group) in groups {
        let Some(group) = group else { continue };
        if anchors.iter().any(|(n, _)| n == group) {
            continue;
        }
        let parent = anchors
            .iter()
            .find(|(n, _)| n == branch)
            .map(|(_, id)| id.clone());
        let id = ensure_slice(con, group, parent.as_deref())?;
        anchors.push((group.to_owned(), id));
    }
    ensure_slice(con, "Час", None)?;
    Ok(())
}

/// The label of a slice, created if missing (`label_schema.ensure_slice`).
pub(crate) fn ensure_slice(con: &Connection, name: &str, parent: Option<&str>) -> Result<String> {
    if let Some(id) = con
        .query_row(
            "SELECT label_id FROM label_slices WHERE name=?",
            [name],
            |r| r.get(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    let id = uuid::Uuid::new_v4().to_string();
    con.execute(
        "INSERT INTO labels(id,name,name_key,level,service,sensitive,nsfw,created_at,updated_at)
         VALUES(?,?,?, 'shared', ?, 0, 0, datetime('now'), datetime('now'))",
        params![id, name, name_key(name), name == tree::SERVICE],
    )?;
    con.execute(
        "INSERT INTO label_slices VALUES(?,?,?)",
        params![id, parent, name],
    )?;
    Ok(id)
}
