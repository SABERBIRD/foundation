//! Copying files so that a cut-off copy is never taken for a whole one.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

const CHUNK: usize = 1 << 20;

/// `x` → `x.part`: the name a file has while it is being written.
pub(crate) fn part(p: &Path) -> PathBuf {
    let mut n = p.file_name().unwrap_or_default().to_os_string();
    n.push(".part");
    p.with_file_name(n)
}

pub(crate) fn sha(p: &Path) -> io::Result<[u8; 32]> {
    let mut f = File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0; CHUNK];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(h.finalize().into());
        }
        h.update(&buf[..n]);
    }
}

/// Copy `from` over `to`, on the disk before it answers. `step` gets the bytes of each piece and says
/// whether to go on; the answer is the content's hash, or `None` when stopped (then `to` is gone).
pub(crate) fn copy(from: &Path, to: &Path, step: &mut dyn FnMut(u64) -> bool) -> io::Result<Option<[u8; 32]>> {
    if let Some(d) = to.parent() {
        fs::create_dir_all(d)?;
    }
    let mut src = File::open(from)?;
    let mut dst = File::create(to)?;
    let mut h = Sha256::new();
    let mut buf = vec![0; CHUNK];
    let mut run = || -> io::Result<bool> {
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                return dst.sync_all().map(|_| true);
            }
            dst.write_all(&buf[..n])?;
            h.update(&buf[..n]);
            if !step(n as u64) {
                return Ok(false);
            }
        }
    };
    let done = run();
    drop(dst);
    match done {
        Ok(true) => {}
        other => {
            let _ = fs::remove_file(to);
            return other.map(|_| None);
        }
    }
    // when the file was made matters for a tool or a model the user looks at; a failure changes nothing
    if let Ok(t) = fs::metadata(from).and_then(|m| m.modified()) {
        let _ = File::options().write(true).open(to).and_then(|f| f.set_modified(t));
    }
    // a program stays one that can be started
    let _ = fs::metadata(from).and_then(|m| fs::set_permissions(to, m.permissions()));
    Ok(Some(h.finalize().into()))
}

/// Every file under `p` (or `p` itself). A link to a file counts as the file (libraries often have them); links
/// to folders are not followed.
pub(crate) fn walk(p: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        match fs::symlink_metadata(&d) {
            Ok(m) if m.is_dir() => {
                let mut kids: Vec<PathBuf> =
                    fs::read_dir(&d).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
                kids.sort();
                stack.extend(kids.into_iter().rev());
            }
            Ok(m) if m.is_file() || (m.is_symlink() && d.is_file()) => out.push(d),
            _ => {}
        }
    }
    out
}

pub(crate) fn size(p: &Path) -> u64 {
    walk(p).iter().filter_map(|f| fs::metadata(f).ok()).map(|m| m.len()).sum()
}

/// Whether two folders lie on one disk: a small file can be renamed from one to the other.
pub(crate) fn same_disk(a: &Path, b: &Path) -> bool {
    if fs::create_dir_all(a).is_err() || fs::create_dir_all(b).is_err() {
        return false;
    }
    let name = format!("disk-{}.part", uuid::Uuid::new_v4().simple());
    let (x, y) = (a.join(&name), b.join(&name));
    let ok = fs::write(&x, b"").is_ok() && fs::rename(&x, &y).is_ok();
    let _ = fs::remove_file(&x);
    let _ = fs::remove_file(&y);
    ok
}

/// Whether every file of `a` is in `b` with the same content.
pub(crate) fn all_in(a: &Path, b: &Path) -> bool {
    walk(a).iter().all(|f| {
        let Ok(rel) = f.strip_prefix(a) else { return false };
        let g = if rel.as_os_str().is_empty() { b.to_path_buf() } else { b.join(rel) };
        let len = |p: &Path| fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len());
        len(f).is_some() && len(f) == len(&g) && matches!((sha(f), sha(&g)), (Ok(x), Ok(y)) if x == y)
    })
}

/// Remove a folder and the folders in it that hold nothing; anything with a file stays.
pub(crate) fn remove_empty(dir: &Path) {
    if let Ok(r) = fs::read_dir(dir) {
        for e in r.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                remove_empty(&e.path());
            }
        }
    }
    let _ = fs::remove_dir(dir);
}
