//! A text saved over a file that another program may have changed meanwhile: what the user has in the window and what
//! came into the file from outside both stay. One code for every text the window edits (stories, typed notes, the text
//! of a dictation).

use std::path::Path;

use similar::{capture_diff_slices, Algorithm, DiffOp};

use crate::{err, front, Res};

/// The same lines of `a` and `b`, in one order, as pairs of their places. Empty lines and spaces at the end of a line
/// do not count.
fn same(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    let full = |v: &[&str]| -> (Vec<usize>, Vec<String>) {
        (0..v.len())
            .filter(|&i| !v[i].trim().is_empty())
            .map(|i| (i, v[i].trim_end().to_string()))
            .unzip()
    };
    let ((ai, a), (bi, b)) = (full(a), full(b));
    let mut out = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &a, &b) {
        if let DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = op
        {
            out.extend((0..len).map(|k| (ai[old_index + k], bi[new_index + k])));
        }
    }
    out
}

/// Which lines of `new` were in `old` already, in the same order (empty lines are never marked).
pub fn known(old: &[&str], new: &[&str]) -> Vec<bool> {
    let mut out = vec![false; new.len()];
    for (_, i) in same(old, new) {
        out[i] = true;
    }
    out
}

/// The text to save. `was`: what the window started from (or saved last); `mine`: what it holds now; `theirs`: what the
/// file holds now. All of `mine` stays as it is, and every line that came into the file since `was` is put at its place
/// in it. So a line changed on both sides is there twice, and nothing written on either side is lost. When nothing was
/// changed in the window, the file stays as it is.
pub fn keep_both(was: &str, mine: &str, theirs: &str) -> String {
    let lines = |s| str::lines(s).collect::<Vec<_>>();
    let (w, m, t) = (lines(was), lines(mine), lines(theirs));
    if w == m {
        return theirs.to_string();
    }
    let mut old = known(&w, &t);
    // the place in `mine` of each line of the file that is there too
    let mut place = vec![None; t.len()];
    for (i, j) in same(&m, &t) {
        place[j] = Some(i);
        old[j] = true;
    }
    let came = |j: usize| !old[j] && !t[j].trim().is_empty();
    let blank = |j: usize| t[j].trim().is_empty();

    let mut out: Vec<&str> = Vec::new();
    let (mut done, mut j) = (0, 0);
    while j < t.len() {
        if !came(j) {
            j += 1;
            continue;
        }
        // the lines that came together, with the empty lines between them
        let (start, mut end) = (j, j + 1);
        while let Some(next) = (end..t.len()).find(|&k| !blank(k)).filter(|&k| came(k)) {
            end = next + 1;
        }
        j = end;
        // before the next line that is in both, or at the end
        let at = place[end..].iter().flatten().next().copied();
        let at = at.unwrap_or(m.len()).max(done);
        out.extend(&m[done..at]);
        done = at;
        if start > 0 && blank(start - 1) && out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push("");
        }
        out.extend(&t[start..end]);
        if at < m.len() && end < t.len() && blank(end) {
            out.push("");
        }
    }
    let last_is_theirs = done == m.len() && !out.is_empty();
    out.extend(&m[done..]);
    let eol = if theirs.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut text = out.join(eol);
    if !text.is_empty() && (mine.ends_with('\n') || (last_is_theirs && theirs.ends_with('\n'))) {
        text.push_str(eol);
    }
    text
}

/// How many times a file that changes under our hands is read again.
const TRIES: usize = 20;

/// Change a file another program may be writing too: `make` gets the text the file has at that moment and gives the new
/// one, and it is written only over the very text it was made from; if the file changed meanwhile, all of this is done
/// again. Returns whether the file is different now.
pub fn change(path: &Path, mut make: impl FnMut(&str) -> Res<String>) -> Res<bool> {
    for _ in 0..TRIES {
        let old = std::fs::read_to_string(path).map_err(err)?;
        let new = make(&old)?;
        if new == old {
            return Ok(false);
        }
        match front::swap(path, &old, &new) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            // some programs let the file they have open be written, but not replaced
            Err(e) => {
                if std::fs::read_to_string(path).is_ok_and(|now| now == old) {
                    return std::fs::write(path, &new).map(|()| true).map_err(|_| e);
                }
            }
        }
    }
    Err("файл весь час міняється".into())
}

/// Save a plain text file edited in the window ([`keep_both`]). A mark at the start of the file stays.
pub fn save(path: &Path, was: &str, mine: &str) -> Res<bool> {
    fn bare(s: &str) -> &str {
        s.strip_prefix('\u{feff}').unwrap_or(s)
    }
    change(path, |now| {
        let mark = &now[..now.len() - bare(now).len()];
        Ok(format!(
            "{mark}{}",
            keep_both(bare(was), bare(mine), bare(now))
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_came_from_outside_goes_to_its_place() {
        let was = "один\n\nдва\n\nтри\n";
        let mine = "один!\n\nдва\n\nтри\n";
        // at the end, in the middle, at the start
        assert_eq!(
            keep_both(was, mine, "один\n\nдва\n\nтри\nчотири\n"),
            "один!\n\nдва\n\nтри\nчотири\n"
        );
        assert_eq!(
            keep_both(was, mine, "один\n\nдва\n\nдва з половиною\nі ще\n\nтри\n"),
            "один!\n\nдва\n\nдва з половиною\nі ще\n\nтри\n"
        );
        assert_eq!(
            keep_both(was, "один\n\nдва\n\nтри!\n", "нуль\nодин\n\nдва\n\nтри\n"),
            "нуль\nодин\n\nдва\n\nтри!\n"
        );
        // both wrote at the end
        assert_eq!(
            keep_both("а\n", "а\nмоє", "а\n\nчуже\n"),
            "а\nмоє\n\nчуже\n"
        );
        // nothing came: the window's text to the letter, only the line ends are the file's
        assert_eq!(
            keep_both(was, "інше \n\n\nзовсім", was),
            "інше \n\n\nзовсім"
        );
        assert_eq!(
            keep_both("а\r\nб", "а\nв", "а\r\nб\r\nг\r\n"),
            "а\r\nв\r\nг\r\n"
        );
    }

    #[test]
    fn one_line_changed_on_both_sides_is_there_twice() {
        assert_eq!(
            keep_both("а\nб\nв\n", "а\nб моє\nв\n", "а\nб чуже\nв\n"),
            "а\nб моє\nб чуже\nв\n"
        );
        // a line that both wrote the same way is there once
        assert_eq!(keep_both("а\n", "а\nб\nв\n", "а\nб\n"), "а\nб\nв\n");
        // what the window shows is saved whole, though the other program saved an older copy without it
        assert_eq!(
            keep_both("а\nб\nв\n", "а\nб\nв!\n", "а\nдописане\n"),
            "а\nб\nв!\nдописане\n"
        );
        // he took a line out in the window, the other program left it: it stays out
        assert_eq!(keep_both("а\nб\n", "а\n", "а\nб\nчуже\n"), "а\nчуже\n");
        // nothing was changed in the window: the file is as the other program left it
        assert_eq!(keep_both("а\nб\n", "а\r\nб", "б\n"), "б\n");
    }

    #[test]
    fn no_line_of_either_side_is_lost_and_nothing_piles_up() {
        let mut seed = 11u32;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as usize % n
        };
        let mut edit = |v: &[String], tag: &str| -> Vec<String> {
            let mut v = v.to_vec();
            for k in 0..pick(4) {
                let at = pick(v.len() + 1);
                match pick(4) {
                    0 if at < v.len() => drop(v.remove(at)),
                    1 if at < v.len() => v[at].push_str(tag),
                    2 => v.insert(at, String::new()),
                    _ => v.insert(at, format!("{tag}{k}")),
                }
            }
            v
        };
        let base: Vec<String> = ["а", "б", "", "в", "а", "г"].map(String::from).into();
        for _ in 0..4000 {
            let was = edit(&base, "x");
            let (mine, theirs) = (edit(&was, "м"), edit(&was, "ч"));
            let [w, m, t] = [&was, &mine, &theirs].map(|v| v.join("\n"));
            let now = keep_both(&w, &m, &t);
            if w.lines().eq(m.lines()) {
                assert_eq!(now, t);
                continue;
            }
            // the window's text is there line by line, in its order
            let mut left = now.lines();
            for l in m.lines() {
                assert!(left.any(|x| x == l), "{l:?} of {m:?} is not in {now:?}");
            }
            for l in theirs.iter().filter(|l| l.contains('ч')) {
                assert!(now.lines().any(|x| x == l), "{l:?} is not in {now:?}");
            }
            // saved once more, or after another change in the window: what came is still there once
            assert_eq!(keep_both(&w, &m, &now), now);
            let next = format!("{m}\nдалі");
            let after = keep_both(&m, &next, &now);
            let count = |s: &str| s.lines().filter(|l| !l.is_empty()).count();
            assert_eq!(count(&after), count(&now) + 1, "{now:?} became {after:?}");
        }
    }

    #[test]
    fn a_file_that_changes_at_that_very_moment_is_read_again() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("н.txt");
        std::fs::write(&p, "\u{feff}а\r\n").unwrap();
        assert!(save(&p, "\u{feff}а\r\n", "а!").unwrap());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "\u{feff}а!");
        assert!(!save(&p, "а!", "а!").unwrap());

        let mut n = 0;
        let changed = change(&p, |now| {
            n += 1;
            if n <= 2 {
                std::fs::write(&p, format!("чуже {n}")).unwrap();
            }
            Ok(format!("{now}, моє"))
        });
        assert_eq!((changed, n), (Ok(true), 3));
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "чуже 2, моє");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
        assert!(save(&tmp.path().join("немає.txt"), "", "x").is_err());
    }

    /// Some programs let the file they have open be written, but not replaced.
    #[cfg(windows)]
    #[test]
    fn a_file_held_open_is_written_in_place() {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("н.txt");
        std::fs::write(&p, "а\nчуже\n").unwrap();
        let read_and_write = 1 | 2;
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(read_and_write)
            .open(&p)
            .unwrap();
        assert!(save(&p, "а\n", "а!\n").unwrap());
        drop(held);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "а!\nчуже\n");
        // nobody may write it: said so, and it stays as it was
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&p)
            .unwrap();
        assert!(save(&p, "а!\n", "б\n").is_err());
        drop(held);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "а!\nчуже\n");
    }
}
