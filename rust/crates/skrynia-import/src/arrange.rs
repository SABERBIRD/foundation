//! Moving the files of the old layout (`2025/03/2025-03-04_120000_ab12.jpg`, a folder of the year and
//! month and a name of the date) into the archive's top under their own names, as one action the user
//! runs himself: first a preview ([`plan_to_root`]), then, on his word, [`apply`].
//!
//! Only files in year/month folders of the originals' folder move; folders the user made, the archive's
//! own folders (`.incoming` in it, and the data folder's `.skrynia`, `кеш` and the rest, which lie outside
//! the originals) are not touched. Files in the bin move with the rest, since they are still kept. A name already taken gets ` (2)`, ` (3)`…
//! Nothing is written over. The files move first; then every path in the database changes in one
//! transaction; if anything fails, the files that moved go back and the database stays as it was. A
//! year/month folder is removed only when it is empty afterwards.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use skrynia_store::{journal, Error, Priority, Result, Writer};

use crate::import::volume_path;

/// One file to move: its id, where it lies now and where it goes (paths inside the originals' folder).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub file_id: String,
    pub from: String,
    pub to: String,
    /// The file's own name was taken, so it gets ` (2)` or the like.
    pub renamed: bool,
}

/// What [`apply`] would do.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub volume_id: i64,
    pub root: PathBuf,
    pub moves: Vec<Move>,
}

impl Plan {
    /// The preview: how many files move, from which folders, and which get another name.
    pub fn to_json(&self) -> Value {
        let mut folders: BTreeMap<String, usize> = BTreeMap::new();
        for m in &self.moves {
            let folder = m.from.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
            *folders.entry(folder.to_string()).or_default() += 1;
        }
        json!({
            "files": self.moves.len(),
            "folders": folders.into_iter().map(|(f, n)| json!({"folder": f, "files": n})).collect::<Vec<_>>(),
            "renamed": self.moves.iter().filter(|m| m.renamed).map(|m| json!({"from": m.from, "to": m.to})).collect::<Vec<_>>(),
            "sample": self.moves.iter().take(20).map(|m| json!({"from": m.from, "to": m.to})).collect::<Vec<_>>(),
        })
    }
}

/// A path of the old layout: `YYYY/MM/name`.
fn dated(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    parts.len() == 3
        && parts[0].len() == 4
        && parts[0].bytes().all(|b| b.is_ascii_digit())
        && parts[1].len() == 2
        && parts[1].bytes().all(|b| b.is_ascii_digit())
        && !parts[2].is_empty()
}

/// The file's own name: from where it was first found; the name on disk when that is not known.
fn own_name(origin: Option<&str>, disk: &str) -> String {
    let name = origin
        .and_then(|p| p.rsplit(['/', '\\']).next())
        .map(str::trim)
        .filter(|n| !n.is_empty() && *n != "." && *n != ".." && !n.contains(':'))
        .unwrap_or(disk);
    name.to_string()
}

/// `name (n).ext`
fn numbered(name: &str, n: usize) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => format!("{} ({n}){}", &name[..i], &name[i..]),
        _ => format!("{name} ({n})"),
    }
}

/// The preview: every file of the year/month folders with the name it would get at the top.
pub fn plan_to_root(con: &Connection) -> Result<Plan> {
    let (vid, root) = volume_path(con, None)?;
    // names at the top already: on disk (any file or folder) and in the database; Windows does not tell
    // big letters from small, so neither does this
    let mut taken: HashSet<String> = HashSet::new();
    if let Ok(dir) = fs::read_dir(&root) {
        for e in dir.flatten() {
            taken.insert(e.file_name().to_string_lossy().to_lowercase());
        }
    }
    let mut st = con.prepare(
        "SELECT l.file_id, l.rel_path,
                (SELECT o.path FROM origins o WHERE o.file_id=l.file_id ORDER BY o.id LIMIT 1)
         FROM locations l WHERE l.volume_id=? ORDER BY l.rel_path",
    )?;
    let rows = st
        .query_map([vid], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?.replace('\\', "/"),
                r.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (_, rel, _) in &rows {
        if !rel.contains('/') {
            taken.insert(rel.to_lowercase());
        }
    }
    let mut moves = Vec::new();
    for (fid, rel, origin) in rows {
        if !dated(&rel) {
            continue;
        }
        let disk = rel.rsplit('/').next().unwrap_or(&rel);
        let name = own_name(origin.as_deref(), disk);
        let mut to = name.clone();
        let mut n = 2;
        while taken.contains(&to.to_lowercase()) {
            to = numbered(&name, n);
            n += 1;
        }
        taken.insert(to.to_lowercase());
        moves.push(Move {
            file_id: fid,
            from: rel,
            renamed: to != name,
            to,
        });
    }
    Ok(Plan {
        volume_id: vid,
        root,
        moves,
    })
}

/// What [`apply`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub moved: usize,
    /// Year/month folders removed because nothing was left in them.
    pub folders_removed: usize,
}

fn io_err(msg: String) -> Error {
    Error::Io(io::Error::other(msg))
}

/// Move the files as `plan` says. All or nothing: if a file cannot move or the database cannot be
/// changed, every file that moved goes back and the database is as it was.
pub fn apply(writer: &Writer, plan: &Plan) -> Result<Applied> {
    let root = &plan.root;
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new();
    let back = |done: &[(PathBuf, PathBuf)]| {
        for (from, to) in done.iter().rev() {
            let _ = fs::rename(to, from);
        }
    };
    for m in &plan.moves {
        let from = root.join(&m.from);
        let to = root.join(&m.to);
        // never written over: a name that turned up since the preview stops the whole move
        let step = if to.exists() || fs::symlink_metadata(&to).is_ok() {
            Err(io_err(format!(
                "«{}» уже є в корені архіву; нічого не перекладено",
                m.to
            )))
        } else if !from.is_file() {
            Err(io_err(format!(
                "файлу «{}» немає на місці; нічого не перекладено",
                m.from
            )))
        } else {
            fs::rename(&from, &to).map_err(Error::Io)
        };
        if let Err(e) = step {
            back(&done);
            return Err(e);
        }
        done.push((from, to));
    }
    let moves = plan.moves.clone();
    let vid = plan.volume_id;
    let changed = writer
        .submit(Priority::User, move |con| {
            for m in &moves {
                let n = con.execute(
                    "UPDATE locations SET rel_path=?1 WHERE file_id=?2 AND volume_id=?3 AND rel_path=?4",
                    params![m.to, m.file_id, vid, m.from],
                )?;
                if n != 1 {
                    return Err(io_err(format!(
                        "у базі «{}» записано не там; нічого не перекладено",
                        m.from
                    )));
                }
                let mut data = Map::new();
                data.insert("from".into(), m.from.clone().into());
                data.insert("to".into(), m.to.clone().into());
                journal::log(
                    con,
                    "move",
                    "file",
                    &Value::from(m.file_id.clone()),
                    Some(&data),
                    None,
                    Some(1),
                )?;
            }
            Ok(())
        })
        .wait();
    if let Err(e) = changed {
        back(&done);
        return Err(e);
    }
    // the year/month folders that are empty now (a folder with anything left in it stays)
    let mut folders_removed = 0;
    let mut months: Vec<PathBuf> = plan
        .moves
        .iter()
        .filter_map(|m| m.from.rsplit_once('/').map(|(d, _)| root.join(d)))
        .collect();
    months.sort();
    months.dedup();
    let mut years: Vec<PathBuf> = months
        .iter()
        .filter_map(|m| m.parent().map(Path::to_path_buf))
        .collect();
    years.sort();
    years.dedup();
    for dir in months.iter().chain(years.iter()) {
        if dir.starts_with(root) && dir != root && fs::remove_dir(dir).is_ok() {
            folders_removed += 1;
        }
    }
    Ok(Applied {
        moved: plan.moves.len(),
        folders_removed,
    })
}
