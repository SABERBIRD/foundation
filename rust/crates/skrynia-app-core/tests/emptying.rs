//! The bin empties itself (docs/decisions.md, "The trash empties itself"; scenarios S68–S70), on real files: what
//! goes and when, and above all what must stay. The days pass here by telling each look what the clock says.

mod common;

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::{params, Connection};
use serde_json::{json, Value};
use skrynia_app_core::place::Keeper;
use skrynia_app_core::{browse, pages, Core};
use skrynia_home::Home;
use skrynia_import::emptying::{self, clock_now, remove_file, Done, Remove, Rule};
use skrynia_import::places;
use skrynia_import::trash::Moved;
use skrynia_store::Priority;

const DAY: i64 = 86_400;

struct Space {
    core: Arc<Core>,
    home: Home,
    /// The folder of his files.
    root: PathBuf,
    /// What the clock says at the next look.
    now: Cell<i64>,
}

fn write(p: &Path, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// A space with these files at its top. The content of a file is its name.
fn space(dir: &Path, files: &[&str]) -> Space {
    let src = dir.join("звідки");
    let all: Vec<PathBuf> = files.iter().map(|n| src.join(n)).collect();
    for (at, name) in all.iter().zip(files) {
        write(at, name);
    }
    let home = Home::at(dir.join("home"));
    let core = Arc::new(Core::open_or_create_at(&dir.join("Архів"), &home, &mut |_, _| {}).unwrap());
    let s = core.add_paths(&all, "", |_, _| {}).unwrap();
    assert_eq!(s["new"], files.len(), "{s}");
    let root = core.data.join("Оригінали");
    Space { core, home, root, now: Cell::new(clock_now()) }
}

impl Space {
    fn act(&self, name: &str, args: Value) -> Value {
        pages::act(&self.core, name, &args).unwrap_or_else(|e| panic!("{name} {args}: {e}"))
    }

    fn refused(&self, name: &str, args: Value) -> String {
        match pages::act(&self.core, name, &args) {
            Err(e) => e,
            Ok(v) => panic!("{name} {args}: {v}"),
        }
    }

    fn write<T: Send + 'static>(&self, f: impl FnOnce(&Connection) -> skrynia_store::Result<T> + Send + 'static) -> T {
        self.core.writer().submit(Priority::User, f).wait().unwrap()
    }

    /// The id of a file by the content it was made with.
    fn id(&self, name: &str) -> String {
        let p = tempfile::NamedTempFile::new().unwrap();
        fs::write(p.path(), name).unwrap();
        skrynia_import::import::sha256_file(p.path()).unwrap()
    }

    fn trash(&self, name: &str) {
        self.act("trash", json!({"files": [self.id(name)], "how": "button"}));
        assert!(self.bin(name).is_file() && !self.root.join(name).exists());
    }

    fn restore(&self, name: &str) {
        self.act("restore", json!({"files": [self.id(name)]}));
        assert!(self.root.join(name).is_file() && !self.bin(name).exists());
    }

    /// When he deleted a file, as the archive has it.
    fn deleted_at(&self, name: &str, at: &'static str) {
        let id = self.id(name);
        self.write(move |con| Ok(con.execute("UPDATE files SET trashed_at=? WHERE id=?", [at, &id])?));
    }

    fn bin(&self, name: &str) -> PathBuf {
        self.root.join(".trash").join(name)
    }

    fn look_with(&self, go: &mut dyn FnMut() -> bool, remove: Remove) -> Done {
        emptying::run_at(self.core.writer(), self.now.get(), go, remove).unwrap()
    }

    fn look(&self) -> Done {
        self.look_with(&mut || true, remove_file)
    }

    /// Let `n` days pass, with a look on each; how many files went.
    fn days(&self, n: i64) -> usize {
        (0..n)
            .map(|_| {
                self.now.set(self.now.get() + DAY);
                self.look().files
            })
            .sum()
    }

    fn rule(&self, days: i64, gb: i64) {
        self.write(move |con| Rule { days, gb }.save(con));
    }

    /// What the page «Кошик» says of a file; `null` when it is not there.
    fn on_page(&self, name: &str) -> Value {
        let id = self.id(name);
        let page = pages::page(&self.core, "trash", &json!({})).unwrap();
        let v = page["files"].as_array().unwrap().iter().find(|f| f["id"] == json!(id)).cloned();
        v.unwrap_or(Value::Null)
    }

    /// The archive has the file, not in the bin, and shows it where it lies.
    fn whole(&self, name: &str) {
        let at = browse::on_disk(&self.core, &self.id(name)).unwrap();
        assert_eq!(fs::read_to_string(&at).unwrap(), name, "{at:?}");
        assert!(!at.to_string_lossy().contains(".trash"), "{at:?}");
        assert_eq!(self.on_page(name), Value::Null);
    }
}

// ---------------------------------------------------------------- when a file goes

#[test]
fn a_file_goes_after_thirty_days_and_not_a_day_before() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["лист.txt", "план.txt"]);
    let id = s.id("лист.txt");
    s.act("mark", json!({"files": [id], "name": "Папери", "sign": 1}));
    s.trash("лист.txt");
    assert_eq!(s.on_page("лист.txt")["left"], 30);
    assert_eq!(s.look(), Done::default());
    assert_eq!(s.days(10), 0);
    assert_eq!(s.on_page("лист.txt")["left"], 20);
    assert_eq!(s.days(19), 0);
    assert_eq!(s.on_page("лист.txt")["left"], 1);
    assert!(s.bin("лист.txt").is_file());

    s.now.set(s.now.get() + DAY);
    let done = s.look();
    assert_eq!((done.files, done.bytes, done.failed), (1, "лист.txt".len() as i64, 0));
    assert!(!s.bin("лист.txt").exists() && !s.root.join("лист.txt").exists());
    s.whole("план.txt");
    assert_eq!(s.on_page("лист.txt"), Value::Null);
    assert_eq!(browse::overview(&s.core).unwrap()["trashed"], 0);
    // it is said what happened, by nobody
    let journal = pages::page(&s.core, "journal", &json!({})).unwrap().to_string();
    assert!(journal.contains("кошик очищено") && journal.contains("минуло 30 діб — лист.txt"), "{journal}");
    // and there is nothing to bring back
    for (name, args) in [("restore", json!({"files": [id]})), ("trash", json!({"files": [id]}))] {
        assert!(s.refused(name, args).contains("Цього файлу вже немає"));
    }
    assert_eq!(s.days(5), 0);

    // the same file added again comes with what he said of it
    write(&d.path().join("ще раз/лист.txt"), "лист.txt");
    s.core.add_paths(&[d.path().join("ще раз/лист.txt")], "", |_, _| {}).unwrap();
    s.whole("лист.txt");
    let card = pages::page(&s.core, "file_card", &json!({"id": id})).unwrap();
    assert!(card.to_string().contains("Папери") && card["gone"] == json!(false), "{card}");
}

/// A file that is not in the folder any more is not in the bin: it is not counted there, takes no room there and is
/// never erased as one he deleted. The same in an archive of the version before, where one column said both, and there
/// «Оновити архів» leaves the days of the bin as they were.
#[test]
fn a_missing_file_is_never_one_he_deleted() {
    for updated in [false, true] {
        let d = tempfile::tempdir().unwrap();
        let mut s = space(d.path(), &["лист.txt", "план.txt", "рахунок.txt"]);
        s.trash("лист.txt");
        s.deleted_at("лист.txt", "2026-11-02T03:04:05+02:00");
        // he takes one file out of the folder himself
        fs::rename(s.root.join("план.txt"), d.path().join("план.txt")).unwrap();
        let ch = s.core.changes().unwrap();
        let found = ch.look(s.core.writer(), &mut || true).unwrap();
        assert_eq!(found.missing, 1, "{found:?}");
        s.look();
        s.days(12);
        assert_eq!(s.on_page("лист.txt")["left"], 18);
        if updated {
            let Space { core, home, root, now } = s;
            let (data, db) = (core.data.clone(), core.writer().path().to_path_buf());
            drop(Arc::try_unwrap(core).ok().expect("nothing else has it open"));
            common::as_schema(&db, 10);
            assert!(Core::open_at(&data, &home, &mut |_, _| {}).err().unwrap().contains("«Оновити архів»"));
            let up = Core::upgrade(&data, Some(&home)).unwrap();
            assert!(up["backup"].is_string(), "{up}");
            let core = Arc::new(Core::open_at(&data, &home, &mut |_, _| {}).unwrap());
            s = Space { core, home, root, now };
        }
        let id = s.id("лист.txt");
        let of = |sql: &str| -> Vec<(String, Option<String>)> {
            let con = s.core.reader().unwrap();
            let mut st = con.prepare(sql).unwrap();
            let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
            v
        };
        let bin = of("SELECT id,trashed_at FROM files WHERE trashed_at IS NOT NULL AND gone_at IS NULL");
        assert_eq!(bin, [(id.clone(), Some("2026-11-02T03:04:05+02:00".into()))], "updated: {updated}");
        assert_eq!(of("SELECT id,trashed_at FROM files WHERE gone_at IS NOT NULL AND trashed_at IS NULL"), [(s.id("план.txt"), None)]);
        let page = pages::page(&s.core, "trash", &json!({})).unwrap();
        assert_eq!(page["files"].as_array().unwrap().len(), 1, "{page}");
        assert_eq!(browse::overview(&s.core).unwrap()["trashed"], 1);
        let state = pages::page(&s.core, "emptying", &json!({})).unwrap();
        assert_eq!(state["bytes"], json!("лист.txt".len()), "{state}");
        // the days it lay there before the update count
        assert_eq!(s.on_page("лист.txt")["left"], 18, "updated: {updated}");
        assert_eq!((s.days(17), s.days(1), s.days(400)), (0, 1, 0), "updated: {updated}");
        s.whole("рахунок.txt");
        // what he took away himself is where he put it
        assert!(d.path().join("план.txt").is_file());
        let left = of("SELECT id,gone_at FROM files WHERE gone_at IS NOT NULL ORDER BY id");
        assert_eq!(left.len(), 2, "{left:?}");
        // back in the folder it is an ordinary file again, not one taken out of the bin
        fs::rename(d.path().join("план.txt"), s.root.join("план.txt")).unwrap();
        s.core.changes().unwrap().look(s.core.writer(), &mut || true).unwrap();
        s.whole("план.txt");
    }
}

/// The first start after the update: whatever the archive says of when a file was deleted, its thirty days begin now.
#[test]
fn what_lay_in_the_bin_before_the_rule_begins_its_days_now() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["давній.txt", "дивний.txt", "вчорашній.txt"]);
    for f in ["давній.txt", "дивний.txt", "вчорашній.txt"] {
        s.trash(f);
    }
    s.deleted_at("давній.txt", "2019-01-02T03:04:05+02:00");
    s.deleted_at("дивний.txt", "не дата");
    assert_eq!(s.on_page("давній.txt")["left"], 30);
    assert_eq!(s.look(), Done::default());
    assert_eq!(s.on_page("давній.txt")["left"], 30);
    assert_eq!(s.days(29), 0);
    assert_eq!(s.days(1), 3);
}

#[test]
fn never_is_never_and_a_longer_time_is_longer() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt", "б.txt"]);
    s.trash("а.txt");
    s.rule(0, 0);
    s.look();
    assert_eq!(s.days(400), 0);
    assert_eq!(s.on_page("а.txt")["left"], Value::Null);
    // the days it has been there count when he chooses a time later
    s.rule(333, 0);
    assert_eq!(s.on_page("а.txt")["left"], 0);
    s.trash("б.txt");
    assert_eq!(s.look().files, 1);
    assert_eq!(s.days(300), 0);
    assert!(s.bin("б.txt").is_file());
}

/// 6 GB of files with nothing in them, which take no room on a disk of these systems.
#[cfg(unix)]
#[test]
fn over_the_size_the_oldest_files_go_from_the_disk() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt", "б.txt", "в.txt"]);
    let big: i64 = 2 << 30;
    for (name, at) in [
        ("б.txt", "2026-01-02T03:04:05+02:00"),
        ("а.txt", "2026-02-02T03:04:05+02:00"),
        ("в.txt", "2026-03-02T03:04:05+02:00"),
    ] {
        s.trash(name);
        s.deleted_at(name, at);
        fs::set_permissions(s.bin(name), fs::Permissions::from_mode(0o644)).unwrap();
        fs::File::options().write(true).open(s.bin(name)).unwrap().set_len(big as u64).unwrap();
    }
    s.write(move |con| Ok(con.execute("UPDATE files SET size=?", [big])?));
    s.rule(0, 0);
    assert_eq!(s.look(), Done::default());
    let state = pages::page(&s.core, "emptying", &json!({})).unwrap();
    assert_eq!((&state["bytes"], &state["days"], &state["gb"]), (&json!(3 * big), &json!(0), &json!(0)));

    // 16 GB is more than lies there, so nothing is asked
    assert_eq!(s.act("emptying", json!({"days": 0, "gb": 16})), json!({"days": 0, "gb": 16}));
    let asked = s.act("emptying", json!({"days": 0, "gb": 4}));
    assert_eq!(asked["ask"], json!({"files": 1, "bytes": big}), "{asked}");
    assert!(s.bin("б.txt").exists());
    let done = s.act("emptying", json!({"days": 0, "gb": 4, "sure": true}));
    assert_eq!(done["erased"], json!({"files": 1, "bytes": big, "failed": 0}), "{done}");
    assert!(!s.bin("б.txt").exists() && s.bin("а.txt").exists() && s.bin("в.txt").exists());
    let journal = pages::page(&s.core, "journal", &json!({})).unwrap().to_string();
    assert!(journal.contains("Скриня стерла 1 файл, 2 ГБ: кошик більший за 4 ГБ — б.txt"), "{journal}");
}

// ---------------------------------------------------------------- what must stay

#[test]
fn a_restored_file_is_safe_and_one_deleted_again_begins_anew() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt", "б.txt"]);
    s.trash("а.txt");
    s.trash("б.txt");
    s.deleted_at("а.txt", "2026-01-02T03:04:05+02:00");
    s.look();
    assert_eq!(s.days(25), 0);
    s.restore("а.txt");
    s.restore("б.txt");
    // «а» is deleted again before any look: it is another stay
    s.trash("а.txt");
    assert_eq!(s.on_page("а.txt")["left"], 30);
    assert_eq!(s.days(29), 0);
    assert_eq!(s.on_page("а.txt")["left"], 1);
    s.whole("б.txt");
    assert_eq!(s.days(1), 1);
    assert!(!s.bin("а.txt").exists());
    assert_eq!(s.days(60), 0);
    s.whole("б.txt");
}

/// He takes files out just when they are about to be erased: after the look, before the erase.
#[test]
fn what_he_does_meanwhile_goes_first() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt", "б.txt", "в.txt"]);
    for f in ["а.txt", "б.txt", "в.txt"] {
        s.trash(f);
        s.deleted_at(f, "2026-01-02T03:04:05+02:00");
    }
    s.look();
    assert_eq!(s.days(29), 0);
    s.now.set(s.now.get() + DAY);
    let mut asked = 0;
    let done = s.look_with(
        &mut || {
            asked += 1;
            if asked == 1 {
                s.restore("а.txt");
                s.restore("б.txt");
                s.trash("б.txt");
            }
            true
        },
        remove_file,
    );
    assert_eq!((done.files, done.failed), (1, 0));
    s.whole("а.txt");
    assert!(s.bin("б.txt").is_file() && !s.bin("в.txt").exists());

    // a choice that keeps files longer stops an emptying that has begun
    assert_eq!(s.days(29), 0);
    s.now.set(s.now.get() + 3 * DAY);
    let done = s.look_with(
        &mut || {
            s.act("emptying", json!({"days": 0, "gb": 0}));
            true
        },
        remove_file,
    );
    assert_eq!(done, Done::default());
    assert!(s.bin("б.txt").is_file());
    // so does closing the window
    s.rule(30, 0);
    assert_eq!(s.look_with(&mut || false, remove_file), Done::default());
    assert!(s.bin("б.txt").is_file());
    assert_eq!(s.look().files, 1);
}

#[test]
fn nothing_outside_the_bin_and_nothing_unsure_is_erased() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["вдома.txt", "звичайний.txt", "змінений.txt", "підмінений.txt", "у кошику.txt"]);
    // marked as deleted, and lies in its own folder (as the first versions left them, and a folder he took out of Скриня)
    s.deleted_at("вдома.txt", "2020-01-02T03:04:05+02:00");
    for f in ["змінений.txt", "підмінений.txt", "у кошику.txt"] {
        s.trash(f);
    }
    // a file in the bin's folder that Скриня did not put there
    write(&s.bin("чужий.txt"), "чужий");
    write(&s.bin("тека/чужий.txt"), "чужий");
    // another program wrote into one, and put a folder in the place of another
    for f in ["змінений.txt", "підмінений.txt"] {
        remove_file(&s.bin(f)).unwrap();
    }
    write(&s.bin("змінений.txt"), "зовсім інше, що він може шукати");
    write(&s.bin("підмінений.txt/усередині.txt"), "x");
    let page = s.on_page("вдома.txt");
    assert_eq!((&page["stays"], &page["left"]), (&json!(true), &Value::Null), "{page}");
    assert_eq!(s.on_page("у кошику.txt")["stays"], json!(false));
    s.rule(1, 4);
    s.look();
    assert_eq!(s.days(30), 1);
    assert!(!s.bin("у кошику.txt").exists());
    for p in ["вдома.txt", "звичайний.txt"] {
        assert_eq!(fs::read_to_string(s.root.join(p)).unwrap(), p);
    }
    for p in ["чужий.txt", "тека/чужий.txt", "змінений.txt", "підмінений.txt/усередині.txt"] {
        assert!(s.bin(p).is_file(), "{p}");
    }
}

/// The folder `.trash` of the space is replaced by a link to a folder of his: nothing there is touched.
#[cfg(unix)]
#[test]
fn a_bin_that_is_a_link_to_another_folder_is_left_alone() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt"]);
    s.trash("а.txt");
    s.look();
    let other = d.path().join("його тека");
    fs::rename(s.root.join(".trash"), &other).unwrap();
    std::os::unix::fs::symlink(&other, s.root.join(".trash")).unwrap();
    assert_eq!(s.days(40), 0);
    assert!(other.join("а.txt").is_file());
    // a disk that is not connected: the file is not taken for erased
    fs::remove_file(s.root.join(".trash")).unwrap();
    assert_eq!(s.days(10), 0);
    assert_ne!(s.on_page("а.txt"), Value::Null);
    fs::rename(&other, s.root.join(".trash")).unwrap();
    assert_eq!(s.days(1), 1);
}

/// The date of the device jumps ten years ahead and back again, and then to the past.
#[test]
fn a_wrong_clock_erases_nothing_early() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt"]);
    s.trash("а.txt");
    s.look();
    assert_eq!(s.days(2), 0);
    let right = s.now.get();
    for _ in 0..5 {
        for wrong in [right + 3650 * DAY, right + 3650 * DAY + 60, 0, right] {
            s.now.set(wrong);
            assert_eq!(s.look(), Done::default(), "{wrong}");
        }
    }
    // of all that only the five minutes at the wrong date are counted, not the years
    assert_eq!(s.days(27), 0);
    assert!(s.bin("а.txt").is_file());
    assert_eq!(s.days(1), 1);
}

/// A copy of an archive whose files are somewhere else must not erase them.
#[test]
fn an_archive_whose_files_lie_elsewhere_erases_nothing() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt"]);
    s.trash("а.txt");
    s.look();
    s.write(|con| Ok(con.execute("UPDATE bin_stays SET begun=begun-100*86400", [])?));
    let away = d.path().join("інша тека");
    fs::rename(&s.root, &away).unwrap();
    let to = away.to_string_lossy().into_owned();
    s.write(move |con| Ok(con.execute("UPDATE volumes SET path=?", [to])?));
    assert_eq!(skrynia_app_core::emptying::empty(&s.core, &mut || true).unwrap(), Done::default());
    let r = s.act("emptying", json!({"days": 1, "gb": 4, "sure": true}));
    assert_eq!(r["erased"]["files"], 0, "{r}");
    assert!(away.join(".trash/а.txt").is_file());
}

// ---------------------------------------------------------------- his choice

#[test]
fn a_choice_that_would_erase_files_asks_first() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt", "б.txt"]);
    let state = || pages::page(&s.core, "emptying", &json!({})).unwrap();
    let choices = json!([[0, 1, 3, 7, 14, 21, 30, 60, 90, 333], [0, 4, 16, 32, 256]]);
    assert_eq!(json!([state()["all_days"], state()["all_gb"]]), choices);
    assert_eq!((&state()["days"], &state()["gb"], &state()["bytes"]), (&json!(30), &json!(0), &json!(0)));
    s.trash("а.txt");
    s.look();
    assert_eq!(s.days(5), 0);
    s.trash("б.txt");
    s.now.set(clock_now());

    // nothing that old: no question
    assert_eq!(s.act("emptying", json!({"days": 7, "gb": 0})), json!({"days": 7, "gb": 0}));
    // «а» has been there five days: asked, and nothing changes
    let bytes = "а.txt".len();
    assert_eq!(
        s.act("emptying", json!({"days": 3, "gb": 0})),
        json!({"days": 7, "gb": 0, "ask": {"files": 1, "bytes": bytes}})
    );
    assert_eq!(state()["days"], 7);
    assert!(s.bin("а.txt").is_file());
    // «Стерти»
    assert_eq!(
        s.act("emptying", json!({"days": 3, "gb": 0, "sure": true})),
        json!({"days": 3, "gb": 0, "erased": {"files": 1, "bytes": bytes, "failed": 0}})
    );
    assert_eq!(state()["days"], 3);
    assert!(!s.bin("а.txt").exists() && s.bin("б.txt").is_file());
    assert_eq!(s.on_page("б.txt")["left"], 3);
    // a longer time asks nothing
    assert_eq!(s.act("emptying", json!({"days": 0, "gb": 0})), json!({"days": 0, "gb": 0}));
    for odd in [json!({"days": 5, "gb": 0}), json!({"days": 30, "gb": 1}), json!({"days": -1, "gb": 0}), json!({"days": 30}), json!({})] {
        s.refused("emptying", odd);
    }
    assert_eq!(state()["days"], 0);
}

/// Two spaces of one window: each has its own bin, days and choice.
#[test]
fn every_space_empties_its_own_bin() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (space(&d.path().join("А"), &["лист.txt"]), space(&d.path().join("Б"), &["лист.txt"]));
    a.trash("лист.txt");
    b.trash("лист.txt");
    a.act("emptying", json!({"days": 3, "gb": 0}));
    // the choice looked at the bin by the real clock, which went on while the spaces were made
    a.now.set(clock_now());
    b.now.set(clock_now());
    a.look();
    b.look();
    for _ in 0..3 {
        a.days(1);
        b.days(1);
    }
    assert!(!a.bin("лист.txt").exists());
    assert!(b.bin("лист.txt").is_file());
    assert_eq!(b.on_page("лист.txt")["left"], 27);
    assert_eq!(pages::page(&b.core, "emptying", &json!({})).unwrap()["days"], 30);
    b.restore("лист.txt");
    b.whole("лист.txt");
}

// ---------------------------------------------------------------- when it fails halfway

#[test]
fn a_file_that_cannot_be_erased_stays_whole_and_the_rest_goes() {
    let d = tempfile::tempdir().unwrap();
    let names = ["а.txt", "зайнятий.txt", "я.txt"];
    let s = space(d.path(), &names);
    for f in names {
        s.trash(f);
    }
    s.look();
    assert_eq!(s.days(29), 0);
    s.now.set(s.now.get() + DAY);
    let held: Remove = |at| {
        if at.to_string_lossy().contains("зайнятий") {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "зайнятий іншою програмою"));
        }
        remove_file(at)
    };
    let done = s.look_with(&mut || true, held);
    assert_eq!((done.files, done.failed), (2, 1));
    assert_eq!(fs::read_to_string(s.bin("зайнятий.txt")).unwrap(), "зайнятий.txt");
    assert_eq!(s.on_page("зайнятий.txt")["left"], 0);
    // he can still take it back
    s.restore("зайнятий.txt");
    s.whole("зайнятий.txt");
}

/// The bytes are gone and the archive did not get to write it down (the power went off).
#[test]
fn a_file_erased_halfway_leaves_the_bin_at_the_second_look() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt", "б.txt"]);
    s.trash("а.txt");
    s.trash("б.txt");
    s.look();
    assert_eq!(s.days(29), 0);
    s.now.set(s.now.get() + DAY);
    let cut: Remove = |at| {
        remove_file(at)?;
        Err(io::Error::other("вимкнули світло"))
    };
    let done = s.look_with(&mut || true, cut);
    assert_eq!((done.files, done.failed), (0, 2));
    assert!(!s.bin("а.txt").exists());
    assert_ne!(s.on_page("а.txt"), Value::Null);
    let done = s.look();
    assert_eq!((done.files, done.gone), (0, 0), "not there once can be a slow disk");
    let done = s.look();
    assert_eq!((done.files, done.gone), (0, 2));
    assert_eq!(s.on_page("а.txt"), Value::Null);
    assert_eq!(s.look(), Done::default());
}

// ---------------------------------------------------------------- copies, links, replaced files

#[test]
fn a_copy_in_another_folder_takes_the_place_of_the_erased_file() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt"]);
    let (id, root) = (s.id("а.txt"), s.root.clone());
    let fid = id.clone();
    s.write(move |con| {
        let vid = con.query_row("SELECT volume_id FROM locations", [], |r| r.get(0))?;
        places::add_copy(con, &fid, vid, &root, "Копії/а.txt")
    });
    s.trash("а.txt");
    s.look();
    assert_eq!(s.days(30), 1);
    assert!(!s.bin("а.txt").exists());
    s.whole("а.txt");
    assert_eq!(browse::on_disk(&s.core, &id).unwrap(), s.root.join("Копії/а.txt"));
    assert_eq!(s.days(60), 0);
    s.whole("а.txt");
}

/// A copy he took away goes into the bin's folder, where the page does not show it: it leaves by the same rule.
#[test]
fn a_copy_he_took_away_leaves_by_the_same_rule() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt"]);
    let (id, root) = (s.id("а.txt"), s.root.clone());
    s.write(move |con| {
        let vid = con.query_row("SELECT volume_id FROM locations", [], |r| r.get(0))?;
        places::add_copy(con, &id, vid, &root, "Копії/а.txt")?;
        places::remove(con, vid, &root, "Копії/а.txt", &mut Moved::new())
    });
    assert!(s.bin("а.txt").is_file());
    let holds = || pages::page(&s.core, "emptying", &json!({})).unwrap()["bytes"].clone();
    assert_eq!(holds(), "а.txt".len());
    s.look();
    assert_eq!(s.days(29), 0);
    assert_eq!(s.days(1), 1);
    assert!(!s.bin("а.txt").exists());
    assert_eq!(holds(), 0);
    s.whole("а.txt");
}

// ---------------------------------------------------------------- by itself, while the window is open

/// The keeper of an open space: the first look erases nothing of what lies there, a later one what has to go.
#[test]
fn the_open_space_empties_its_bin_by_itself() {
    let d = tempfile::tempdir().unwrap();
    let s = space(d.path(), &["а.txt", "б.txt"]);
    s.trash("а.txt");
    s.deleted_at("а.txt", "2019-01-02T03:04:05+02:00");
    let wait = |what: &dyn Fn() -> bool| {
        let began = Instant::now();
        while !what() {
            assert!(began.elapsed() < Duration::from_secs(60), "it did not happen");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let looked = || {
        let con = s.core.reader().unwrap();
        let n: i64 = con.query_row("SELECT count(*) FROM meta WHERE key='bin_clock'", [], |r| r.get(0)).unwrap();
        n == 1
    };
    let mut keeper = Keeper::start(Arc::clone(&s.core), s.home.clone(), || {});
    wait(&looked);
    keeper.finish();
    assert!(s.bin("а.txt").is_file());

    s.trash("б.txt");
    s.write(|con| {
        con.execute("UPDATE bin_stays SET begun=begun-31*86400", [])?;
        Ok(())
    });
    let mut keeper = Keeper::start(Arc::clone(&s.core), s.home.clone(), || {});
    wait(&|| !s.bin("а.txt").exists());
    keeper.finish();
    assert!(s.bin("б.txt").is_file());
    assert_eq!(s.on_page("б.txt")["left"], 30);
}

/// An archive of the older layout, with its database in its folder and no journal, does the same.
#[test]
fn an_archive_without_a_journal_empties_its_bin_too() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("Архів");
    write(&d.path().join("а.txt"), "а.txt");
    let core = Arc::new(Core::open_or_create(&data).unwrap());
    core.add_paths(&[d.path().join("а.txt")], "", |_, _| {}).unwrap();
    assert!(core.changes().is_none());
    let id: String = core.reader().unwrap().query_row("SELECT id FROM files", [], |r| r.get(0)).unwrap();
    pages::act(&core, "trash", &json!({"files": [id]})).unwrap();
    let there = data.join("Оригінали/.trash/а.txt");
    emptying::run(core.writer(), &mut || true).unwrap();
    assert!(there.is_file());
    core.writer()
        .submit(Priority::User, |con| Ok(con.execute("UPDATE bin_stays SET begun=begun-?", params![31 * DAY])?))
        .wait()
        .unwrap();
    let mut keeper = Keeper::start(Arc::clone(&core), Home::at(d.path().join("home")), || {});
    let began = Instant::now();
    while there.exists() {
        assert!(began.elapsed() < Duration::from_secs(60), "it is still there");
        std::thread::sleep(Duration::from_millis(50));
    }
    keeper.finish();
}
