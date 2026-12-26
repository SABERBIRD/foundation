//! The journal's files in the space (docs/journal.md, section 3): putting this device's lines into its own
//! files, and reading the files of the others.
//!
//! The database has every line of this device, so its files are only ever brought up to it: what a crash cut
//! off or a sync tool damaged at the end is written again. Files of other devices are only read.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rusqlite::{params, Connection, OptionalExtension};
use skrynia_store::Result;

use crate::line::{short, Entry, Header, LANES, VERSION};
use crate::state::State;

/// A part is closed once it is this long.
pub const PART: u64 = 1 << 20;

/// The folder of the journals in a space.
pub fn dir(space: &Path) -> PathBuf {
    space.join(skrynia_home::SERVICE).join("journal")
}

/// The name of this device's folder: the computer's name and the writer's short id.
pub fn own_name(writer: &str) -> String {
    let name: String = skrynia_device::probe::machine_name()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' })
        .take(40)
        .collect();
    format!("{name}-{}", short(writer))
}

fn part_file(folder: &Path, lane: &str, part: i64) -> PathBuf {
    folder.join(lane).join(format!("{part:06}.jsonl"))
}

/// The parts of one lane, in order.
fn parts(folder: &Path, lane: &str) -> Vec<(i64, PathBuf)> {
    let mut v: Vec<(i64, PathBuf)> = fs::read_dir(folder.join(lane))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            // a copy a sync tool made of a part («000001 (2).jsonl») is no part
            let n = p.file_name()?.to_str()?.strip_suffix(".jsonl")?;
            (n.len() >= 6 && n.bytes().all(|b| b.is_ascii_digit())).then(|| (n.parse().ok(), p.clone()))
        })
        .filter_map(|(n, p)| Some((n?, p)))
        .collect();
    v.sort();
    v
}

/// The end of what is whole in one lane of a journal's files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct End {
    pub n: i64,
    pub x: String,
    pub part: i64,
    /// The bytes of that part that are whole.
    pub at: u64,
}

/// Read a lane from `from` on. `each` gets every entry in order; reading stops at the first line that is not
/// whole or does not follow, at a part that is missing, and at a part of a newer format. The writer's header
/// comes with the end.
pub fn read(
    folder: &Path,
    lane: &str,
    from: &End,
    each: &mut dyn FnMut(Entry, &str, &End) -> Result<()>,
) -> Result<(End, Option<Header>)> {
    let mut end = from.clone();
    let mut header = None;
    let all = parts(folder, lane);
    let mut next = end.part.max(1);
    loop {
        let Some((_, path)) = all.iter().find(|p| p.0 == next) else { break };
        let mut bytes = Vec::new();
        let read = File::open(path).and_then(|mut f| {
            if next == end.part {
                f.seek(SeekFrom::Start(end.at))?;
            }
            f.read_to_end(&mut bytes)
        });
        // held by another program, or on its way: the next look reads it
        if read.is_err() {
            break;
        }
        let mut at = if next == end.part { end.at } else { 0 };
        let mut whole = true;
        for raw in bytes.split_inclusive(|b| *b == b'\n') {
            let line = match raw.strip_suffix(b"\n").map(std::str::from_utf8) {
                Some(Ok(l)) => l,
                _ => {
                    whole = false;
                    break;
                }
            };
            if at == 0 {
                match Header::read(line) {
                    Some((h, before))
                        if h.v <= VERSION && h.lane == lane && h.part == next && h.after == end.n
                            && (end.n == 0 || before == end.x) =>
                    {
                        if end.n == 0 {
                            end.x = h.writer.clone();
                        }
                        header = Some(h);
                    }
                    _ => {
                        whole = false;
                        break;
                    }
                }
            } else {
                match Entry::read(&end.x, line) {
                    Some((e, x)) if e.n == end.n + 1 => {
                        end.n = e.n;
                        end.x = x;
                        end.part = next;
                        end.at = at + raw.len() as u64;
                        each(e, line, &end)?;
                    }
                    _ => {
                        whole = false;
                        break;
                    }
                }
            }
            at += raw.len() as u64;
            end.part = next;
            end.at = at;
        }
        if !whole {
            break;
        }
        next += 1;
    }
    Ok((end, header))
}

/// Who a journal in the space belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct Other {
    pub folder: PathBuf,
    pub writer: String,
    pub user: String,
    pub name: String,
}

/// The header of a lane's first part, without reading more.
pub fn first_header(folder: &Path, lane: &str) -> Option<Header> {
    let mut f = File::open(part_file(folder, lane, 1)).ok()?;
    let mut buf = vec![0; 4096];
    let n = f.read(&mut buf).ok()?;
    let text = &buf[..n];
    let line = text.split(|b| *b == b'\n').next()?;
    Header::read(std::str::from_utf8(line).ok()?).map(|h| h.0)
}

/// Every journal in the space.
pub fn all(space: &Path) -> Vec<Other> {
    let mut v: Vec<Other> = fs::read_dir(dir(space))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let folder = e.path();
            let h = LANES.iter().find_map(|l| first_header(&folder, l))?;
            // a copy of a journal's folder under another name is not one more journal
            let real = folder.file_name()?.to_str()?.ends_with(&format!("-{}", short(&h.writer)));
            real.then_some(Other { folder, writer: h.writer, user: h.user, name: h.name })
        })
        .collect();
    v.sort_by(|a, b| a.writer.cmp(&b.writer));
    v
}

// ---------------------------------------------------------------- this device's own files

/// This device's own files and how far they are written.
#[derive(Debug)]
pub struct Own {
    folder: PathBuf,
    pub writer: String,
    user: String,
    ends: Vec<End>,
    /// When the last part of each lane was written, as the disk says it.
    left: Vec<Option<SystemTime>>,
}

fn written(p: &Path) -> Option<SystemTime> {
    fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// How this device's files and its database stand to each other.
#[derive(Debug, PartialEq)]
pub enum Stands {
    /// The files have nothing the database does not.
    Behind,
    /// The files go on past the database (the device's data came from a backup): for each lane, the number
    /// of the database's last entry.
    Ahead,
    /// Both went on from the entries with these numbers (the computer was copied).
    Apart(Vec<i64>),
}

impl Own {
    /// Read this device's own files and compare them with the database.
    pub fn open(space: &Path, con: &Connection) -> Result<Option<(Own, Stands)>> {
        let st = State::new(con);
        let (Some(writer), Some(user)) = (st.meta("writer")?, st.meta("user")?) else { return Ok(None) };
        let folder = dir(space).join(own_name(&writer));
        // the computer can have another name now: its journal keeps the folder it has
        let folder = all(space).into_iter().find(|o| o.writer == writer).map_or(folder, |o| o.folder);
        let mut ends = Vec::new();
        let mut ahead = false;
        let mut apart = false;
        let mut common = Vec::new();
        for lane in LANES {
            let last: i64 =
                con.query_row("SELECT coalesce(max(n),0) FROM log_own WHERE lane=?", [lane], |r| r.get(0))?;
            let mut same = 0;
            let mut other = false;
            let mut find = con.prepare_cached("SELECT line FROM log_own WHERE lane=? AND n=?")?;
            let (end, _) = read(&folder, lane, &End::default(), &mut |e, line, _| {
                if e.n > last || other {
                    return Ok(());
                }
                let mine: Option<String> = find.query_row(params![lane, e.n], |r| r.get(0)).optional()?;
                if mine.as_deref() == Some(line) {
                    same = e.n;
                } else {
                    other = true;
                }
                Ok(())
            })?;
            apart |= other;
            ahead |= end.n > last;
            common.push(same);
            ends.push(end);
        }
        let stands = if apart {
            Stands::Apart(common)
        } else if ahead {
            Stands::Ahead
        } else {
            Stands::Behind
        };
        let left = LANES.iter().zip(&ends).map(|(l, e)| written(&part_file(&folder, l, e.part))).collect();
        Ok(Some((Own { folder, writer, user, ends, left }, stands)))
    }

    /// Put the lines the files do not have yet into them. Returns how many. Whatever stops it (a full disk, a
    /// folder that is not there) leaves the rest for the next time.
    pub fn push(&mut self, con: &Connection) -> Result<usize> {
        let mut put = 0;
        for (i, lane) in LANES.iter().enumerate() {
            loop {
                let from = self.ends[i].n;
                let lines: Vec<(i64, String)> = con
                    .prepare_cached("SELECT n,line FROM log_own WHERE lane=? AND n>? ORDER BY n LIMIT 2000")?
                    .query_map(params![lane, from], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                if lines.is_empty() {
                    break;
                }
                put += lines.len();
                self.append(i, lane, &lines)?;
            }
        }
        Ok(put)
    }

    fn append(&mut self, i: usize, lane: &str, lines: &[(i64, String)]) -> Result<()> {
        let end = &mut self.ends[i];
        let mut at = 0;
        while at < lines.len() {
            let new = end.part == 0 || end.at >= PART;
            let (part, from) = if new { (end.part + 1, 0) } else { (end.part, end.at) };
            let mut text = String::new();
            if from == 0 {
                let before = if end.n == 0 { "" } else { &end.x };
                let h = Header {
                    v: VERSION,
                    lane: lane.to_owned(),
                    writer: self.writer.clone(),
                    user: self.user.clone(),
                    name: skrynia_device::probe::machine_name(),
                    part,
                    after: end.n,
                };
                text.push_str(&h.line(before));
                text.push('\n');
            }
            let mut last = None;
            while at < lines.len() && (last.is_none() || from + (text.len() as u64) < PART) {
                text.push_str(&lines[at].1);
                text.push('\n');
                last = Some(at);
                at += 1;
            }
            let path = part_file(&self.folder, lane, part);
            if let Some(d) = path.parent() {
                fs::create_dir_all(d)?;
            }
            let mut f = OpenOptions::new().create(true).truncate(false).write(true).open(&path)?;
            // a line that was cut off here before goes
            if f.metadata()?.len() != from {
                f.set_len(from)?;
            }
            f.seek(SeekFrom::Start(from))?;
            f.write_all(text.as_bytes())?;
            f.sync_data()?;
            if let Some(last) = last {
                let (n, line) = &lines[last];
                end.n = *n;
                end.x = line[line.len() - 18..line.len() - 2].to_owned();
            }
            end.part = part;
            end.at = from + text.len() as u64;
            drop(f);
            self.left[i] = written(&path);
        }
        Ok(())
    }

    /// Whether the files still are as this device left them (another program can have put back older ones).
    pub fn untouched(&self) -> bool {
        LANES.iter().zip(self.ends.iter().zip(&self.left)).all(|(lane, (end, left))| {
            let p = part_file(&self.folder, lane, end.part);
            end.part == 0 || (fs::metadata(&p).is_ok_and(|m| m.len() == end.at) && written(&p) == *left)
        })
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }
}
