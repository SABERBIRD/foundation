//! The journal of changes (docs/journal.md, section 9) under the real actions of the window: a database made
//! again from the journal alone, two and three devices that change one space apart, damaged and cut off
//! files, restored and copied computers, and changes made in the folder by hand.
//!
//! What is compared is read straight from the tables here, not through the journal's own code.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::types::ValueRef;
use rusqlite::Connection;
use serde_json::{json, Value};
use skrynia_app_core::{browse, conflicts, dictate, pages, slices, story, Core};
use skrynia_changes::look::Found;
use skrynia_changes::{book, line, notes, Changes};
use skrynia_faces::people::{self, FaceRef};
use skrynia_home::Home;
use skrynia_import::dupmodel::Model;
use skrynia_import::emptying;
use skrynia_review::labelops;
use skrynia_store::{answers, Priority};

// ---------------------------------------------------------------- a device

struct Device {
    core: Core,
    home: Home,
    space: PathBuf,
}

fn put(p: &Path, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
    old(p, 60);
}

/// Make a file look written a while ago: the look at the folder leaves files that are still being written.
fn old(p: &Path, seconds: u64) {
    let mut perm = fs::metadata(p).unwrap().permissions();
    if perm.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        fs::set_permissions(p, perm).unwrap();
    }
    let f = File::options().write(true).open(p).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(seconds)).unwrap();
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let (p, t) = (e.path(), to.join(e.file_name()));
        if p.is_dir() {
            copy_tree(&p, &t);
        } else {
            let _ = fs::remove_file(&t);
            fs::copy(&p, &t).unwrap();
            let at = fs::metadata(&p).unwrap().modified().unwrap();
            if let Ok(f) = File::options().write(true).open(&t) {
                f.set_modified(at).unwrap();
            }
        }
    }
}

fn open(space: &Path, home: &Path) -> Device {
    let home = Home::at(home);
    let core = Core::open_or_create_at(space, &home, &mut |_, _| {}).unwrap();
    Device { core, home, space: space.to_path_buf() }
}

const FILES: [(&str, &str); 6] = [
    ("Море/хвилі.txt", "хвилі на світанку"),
    ("Море/причал.txt", "старий причал"),
    ("Робота/договір.txt", "договір оренди"),
    ("Робота/рахунок.txt", "рахунок за світло"),
    ("лист.txt", "привіт, як справи"),
    ("список.txt", "хліб, молоко"),
];

/// A space with six files and what is called what: name → id.
fn first(dir: &Path) -> (Device, BTreeMap<&'static str, String>) {
    let src = dir.join("з телефона");
    for (name, text) in FILES {
        put(&src.join(name), text);
    }
    let d = open(&dir.join("А/Архів"), &dir.join("А/home"));
    let all: Vec<PathBuf> = fs::read_dir(&src).unwrap().flatten().map(|e| e.path()).collect();
    let s = d.core.add_paths(&all, "", |_, _| {}).unwrap();
    assert_eq!(s["new"], 6, "{s}");
    old_tree(&d.space.join("Оригінали"));
    let ids = files_by_name(&d.core);
    (d, ids)
}

fn files_by_name(core: &Core) -> BTreeMap<&'static str, String> {
    let con = core.reader().unwrap();
    FILES
        .iter()
        .map(|(name, text)| {
            let id = sha(text);
            let there: bool = con.prepare("SELECT 1 FROM files WHERE id=?").unwrap().exists([&id]).unwrap();
            assert!(there, "{name}");
            (*name, id)
        })
        .collect()
}

fn sha(text: &str) -> String {
    use std::io::Write;
    let mut f = tempfile::NamedTempFile::new().unwrap();
    f.write_all(text.as_bytes()).unwrap();
    skrynia_import::import::sha256_file(f.path()).unwrap()
}

impl Device {
    fn ch(&self) -> &Changes {
        self.core.changes().expect("the space keeps a journal")
    }

    fn act(&self, name: &str, args: Value) -> Value {
        pages::act(&self.core, name, &args).unwrap_or_else(|e| panic!("{name} {args}: {e}"))
    }

    fn write<T: Send + 'static>(&self, f: impl FnOnce(&Connection) -> skrynia_store::Result<T> + Send + 'static) -> T {
        self.core.writer().submit(Priority::User, f).wait().unwrap()
    }

    /// Put a label by its name on files; its id.
    fn mark(&self, name: &str, files: &[&str], sign: i64) -> String {
        let r = self.act("mark", json!({"files": files, "name": name, "sign": sign}));
        r["label"].as_str().unwrap_or_else(|| panic!("{r}")).to_owned()
    }

    /// What the keeper does: everything written down, into the files, the others' read. How many lines of its
    /// own it wrote into its files.
    fn settle(&self) -> usize {
        let (w, ch) = (self.core.writer(), self.ch());
        assert!(ch.check(w, &mut || true).unwrap(), "everything is written down");
        let mut n = ch.push(w).unwrap();
        ch.others(w, &mut || true).unwrap();
        notes::check(ch, w).unwrap();
        n += ch.push(w).unwrap();
        assert!(!ch.needs_check());
        n
    }

    fn look(&self) -> Found {
        let f = self.ch().look(self.core.writer(), &mut || true).unwrap();
        self.ch().push(self.core.writer()).unwrap();
        f
    }

    fn writer_id(&self) -> String {
        let con = self.core.reader().unwrap();
        con.query_row("SELECT value FROM log_meta WHERE key='writer'", [], |r| r.get(0)).unwrap()
    }

    fn journal(&self) -> PathBuf {
        let w = self.writer_id();
        book::all(&self.space).into_iter().find(|o| o.writer == w).expect("its own journal").folder
    }

    /// The device closes and the program starts again.
    fn again(self) -> Device {
        let (space, home) = (self.space.clone(), self.home.dir().to_path_buf());
        drop(self);
        open(&space, &home)
    }

    /// The same space on a computer that has only its folder.
    fn from_the_folder(&self, dir: &Path) -> Device {
        let space = dir.join("Архів");
        copy_tree(&self.space, &space);
        open(&space, &dir.join("home"))
    }
}

/// Carry journals as anything that copies files would: each device's own folder to the other.
fn carry(from: &Device, to: &Device) {
    let own = to.writer_id();
    for o in book::all(&from.space).iter().filter(|o| o.writer != own) {
        copy_tree(&o.folder, &book::dir(&to.space).join(o.folder.file_name().unwrap()));
    }
}

/// Exchange journals until nobody has anything new. Nothing may go back and forth for ever.
fn exchange(all: &[&Device]) {
    for d in all {
        d.settle();
    }
    for round in 0..6 {
        for a in all {
            for b in all {
                if !std::ptr::eq(*a, *b) {
                    carry(a, b);
                }
            }
        }
        let wrote: usize = all.iter().map(|d| d.settle()).sum();
        if wrote == 0 {
            return;
        }
        assert!(round < 4, "the devices keep answering each other");
    }
}

// ---------------------------------------------------------------- what the user has

type Picture = BTreeMap<String, Vec<String>>;

fn table(con: &Connection, out: &mut Picture, name: &str, sql: &str) {
    let mut st = con.prepare(sql).unwrap_or_else(|e| panic!("{name}: {e}"));
    let n = st.column_count();
    let mut rows = st.query([]).unwrap();
    let mut v = Vec::new();
    while let Some(r) = rows.next().unwrap() {
        let row: Vec<String> = (0..n)
            .map(|i| match r.get_ref(i).unwrap() {
                ValueRef::Null => "∅".into(),
                ValueRef::Integer(x) => x.to_string(),
                ValueRef::Real(x) => format!("{x:.6}"),
                // the order of the keys means nothing
                ValueRef::Text(t) => match serde_json::from_slice::<Value>(t) {
                    Ok(Value::Object(m)) => {
                        let m: BTreeMap<String, Value> = m.into_iter().collect();
                        json!(m).to_string()
                    }
                    _ => String::from_utf8_lossy(t).into_owned(),
                },
                ValueRef::Blob(b) => format!("{b:?}"),
            })
            .collect();
        v.push(row.join(" ¦ "));
    }
    v.sort();
    out.insert(name.to_owned(), v);
}

/// The archive's own labels are worked out again on every device; what is compared is what he said.
const HIS: &str = "(l.role IN ('tag','entity','collection','smart') OR l.id IN (SELECT label_id FROM user_labels)
    OR l.id IN (SELECT label_id FROM label_aliases) OR l.id IN (SELECT label_id FROM personal_label_names))";

/// What is said of a file that is not in the folder any more waits in the journal; another device has it in
/// its database when the file comes.
const HERE: &str = "file_id NOT IN (SELECT id FROM files WHERE gone_at IS NOT NULL)";

fn picture(d: &Device) -> Picture {
    let con = d.core.reader().unwrap();
    let mut p = Picture::new();
    table(
        &con,
        &mut p,
        "labels",
        &format!(
            "SELECT l.id,l.name,l.name_key,l.role,l.context_parent,l.level,l.author,l.sensitive,l.nsfw,l.created_at,
             json_remove(l.properties,'$.start','$.end','$.size','$.confidence','$.last_batch','$.quality','$.aliases','$.sure','$.learn')
             FROM labels l WHERE {HIS}"
        ),
    );
    table(
        &con,
        &mut p,
        "his labels on files",
        &format!("SELECT label_id,file_id,user_id,yes,how,at,said FROM user_labels WHERE {HERE}"),
    );
    table(
        &con,
        &mut p,
        "carried",
        &format!("SELECT label_id,file_id,user_id,who,yes,how,confidence,said,at FROM user_carried WHERE {HERE}"),
    );
    table(&con, &mut p, "faces", &format!("SELECT label_id,file_id,user_id,face FROM user_faces WHERE {HERE}"));
    table(&con, &mut p, "facts of labels", "SELECT label_id,what,value FROM user_label_facts");
    table(
        &con,
        &mut p,
        "statements",
        &format!(
            "SELECT label_id,file_id,value>0,source,attribution,properties FROM file_labels
             WHERE provenance IN ('user','merge') AND model='' AND {HERE}"
        ),
    );
    table(&con, &mut p, "aliases", "SELECT label_id,user_id,alias,folded FROM label_aliases");
    table(&con, &mut p, "his names", "SELECT label_id,user_id,name FROM personal_label_names");
    table(
        &con,
        &mut p,
        "links",
        "SELECT from_id,to_id,direction,strength,legacy FROM label_links WHERE legacy=2 OR (legacy=0 AND source='user')",
    );
    table(&con, &mut p, "adopted", "SELECT label_id,file_id FROM previously_adopted_events");
    table(
        &con,
        &mut p,
        "facts",
        &format!("SELECT file_id,date,sensitive,keep,chose FROM user_facts WHERE {HERE}"),
    );
    table(
        &con,
        &mut p,
        "origins",
        &format!("SELECT file_id,path,rel,mtime,ctime,batch_id,parent_file_id FROM origins WHERE {HERE}"),
    );
    table(&con, &mut p, "batches", "SELECT id,kind,root,started_at,finished_at,undone_at,stats FROM batches");
    table(
        &con,
        &mut p,
        "decisions",
        "SELECT at,user_id,action,files,labels,answered_proposal,confidence,evidence,versions,session,unanswered,details,
         label_uuids FROM decisions",
    );
    table(
        &con,
        &mut p,
        "journal page",
        "SELECT at,user_id,batch_id,action,entity,entity_id,data,label_refs FROM journal WHERE action NOT IN ('add','copy-seen')",
    );
    // «the decisions after this one» has another number in every database
    table(&con, &mut p, "answers", "SELECT what,about,value FROM user_answers WHERE what NOT IN ('dups_example','label_learning_after')");
    let mut examples: Vec<String> =
        Model::load(&con).unwrap().examples.iter().map(|e| format!("{:?}", (&e.a, &e.b, e.y, e.x))).collect();
    examples.sort();
    p.insert("examples of copies".into(), examples);
    p.insert("notes".into(), service_files(&d.space));
    p
}

fn service_files(space: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for dir in ["labels", "labels/об'єднані", "slices", "stories"] {
        for e in fs::read_dir(space.join(".skrynia").join(dir)).into_iter().flatten().flatten() {
            if !e.path().is_file() {
                continue;
            }
            let text = fs::read_to_string(e.path()).unwrap();
            // the order of the fields in a note's head means nothing
            let mut lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            lines.sort();
            out.push(format!("{dir}/{}: {}", e.file_name().to_string_lossy(), lines.join(" ¦ ")));
        }
    }
    let space_json: Value =
        serde_json::from_str(&fs::read_to_string(space.join(".skrynia/space.json")).unwrap()).unwrap();
    out.push(format!("emoji {}", space_json["emoji"]));
    out.sort();
    out
}

/// Where the files are, as the archive has it.
fn places(d: &Device) -> Picture {
    let con = d.core.reader().unwrap();
    let mut p = Picture::new();
    table(
        &con,
        &mut p,
        "files",
        "SELECT f.id,f.size,f.ext,f.kind,f.batch_id,f.added_at,f.trashed_at,replace(l.rel_path,'\\','/'),
         f.trash_from FROM files f LEFT JOIN locations l ON l.file_id=f.id WHERE f.gone_at IS NULL",
    );
    table(&con, &mut p, "more places", "SELECT file_id,replace(rel_path,'\\','/'),kind FROM extra_places");
    p
}

fn same(a: &Picture, b: &Picture, what: &str) {
    for (k, v) in a {
        let w = &b[k];
        if v != w {
            let only = |x: &[String], y: &[String]| -> Vec<String> { x.iter().filter(|i| !y.contains(i)).cloned().collect() };
            panic!("{what}, {k} ({} and {}):\n one has {:#?}\n the other {:#?}", v.len(), w.len(), only(v, w), only(w, v));
        }
    }
    assert_eq!(a.len(), b.len());
}

fn names_on(d: &Device, file: &str) -> Vec<String> {
    let con = d.core.reader().unwrap();
    let mut st = con
        .prepare("SELECT l.name FROM user_labels u JOIN labels l ON l.id=u.label_id WHERE u.file_id=? AND u.yes=1 ORDER BY 1")
        .unwrap();
    let v = st.query_map([file], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    v
}

/// «Ні» to something the archive noticed (as `actions::dismiss_finding` keeps it).
fn no_finding(d: &Device, key: &str) {
    let key = key.to_owned();
    d.write(move |con| answers::say(con, answers::NOT_FINDING, &key, &json!("2026-12-24 10:00:00")));
}

/// A bit of everything he can do.
fn everything(d: &Device, f: &BTreeMap<&str, String>) {
    let id = |n: &str| f[n].clone();
    let (waves, pier, deal, bill) =
        (id("Море/хвилі.txt"), id("Море/причал.txt"), id("Робота/договір.txt"), id("Робота/рахунок.txt"));
    let (letter, list) = (id("лист.txt"), id("список.txt"));
    let sea = d.mark("Море", &[&waves, &pier], 1);
    d.mark("Море", &[&deal], -1);
    let work = d.mark("Робота", &[&deal, &bill], 1);
    let papers = d.mark("Папери", &[&deal, &bill, &list], 1);
    let shore = d.mark("Берег", &[&pier, &letter], 1);
    let extra = d.mark("Зайва", &[&letter], 1);
    let quiet = d.mark("Тиша", &[&waves], 1);
    let secret = d.mark("Таємниця", &[&letter], 1);
    slices::add_alias(&d.core, &sea, "Sea").unwrap();
    slices::add_alias(&d.core, &sea, "Солоне").unwrap();
    slices::remove_alias(&d.core, &sea, "Солоне").unwrap();
    d.act("rename", json!({"id": quiet, "name": "Спокій"}));
    d.act("merge", json!({"id": shore, "into_id": sea}));
    d.act("delete_label", json!({"id": extra}));
    d.act("label_flag", json!({"id": secret, "flag": "sensitive", "on": true}));
    d.act("hide_label", json!({"id": secret}));
    d.act("kind", json!({"id": work, "kind": "проєкт"}));
    d.act("label_pair", json!({"a": work, "b": papers, "act": "distinct", "name": ""}));
    d.act("label_pair", json!({"a": quiet, "b": sea, "act": "part", "name": ""}));
    d.act("unmark", json!({"files": [list], "label": papers}));
    let dropped = d.act("drop", json!({"files": [bill], "label": papers}));
    d.act("undrop", json!({"file": bill, "label": papers, "was": dropped["was"]}));
    d.act("drop", json!({"files": [deal], "label": papers}));
    d.act("set_date", json!({"id": waves, "use": "custom", "date": "2021-07-14"}));
    d.act("set_date", json!({"id": bill, "use": "custom", "date": "2020-01-02"}));
    d.act("set_date", json!({"id": bill, "use": "clear"}));
    no_finding(d, "перша");
    d.act("trash", json!({"files": [list], "how": ""}));
    // names of people, and a face that is not that person
    let face = |file: &str, i: usize| FaceRef { file: file.to_owned(), index: i, bbox: [0.1, 0.2, 0.3, 0.4] };
    let (a, b, c) = (face(&waves, 0), face(&pier, 1), face(&letter, 0));
    d.write(move |con| {
        let olha = people::name_faces(con, &[a, b, c.clone()], "Ольга")?;
        people::not_person(con, &c, &olha)?;
        labelops::dismiss(con, &[waves, pier].into_iter().collect()).unwrap();
        answers::add(con, answers::NOT_PROJECTS, &json!("Робота"))?;
        answers::say(con, answers::NAMED_SERIES, "a|b", &json!("Прогулянка"))
    });
    // descriptions and stories
    let batch: i64 =
        d.core.reader().unwrap().query_row("SELECT max(id) FROM batches", [], |r| r.get(0)).unwrap();
    let s = story::write(&d.core, Some(batch), "Ранок біля моря. Потім робота.").unwrap();
    story::edit(&d.core, s["name"].as_str().unwrap(), s["body"].as_str().unwrap(), "Ранок біля моря.").unwrap();
    slices::save(&d.core, "Морське", &json!({"filter": {"all": [{"label": "Море"}]}}), None).unwrap();
    dictate::save_note(&d.space.join("Нотатки"), "не забути ключі").unwrap();
    let two = [(f["лист.txt"].clone(), f["список.txt"].clone(), [0.1, 0.2, 0.0, 1.0, 0.0, 0.5])];
    d.write(move |con| {
        let mut m = Model::load(con)?;
        m.answer(&two, 1.0);
        m.save(con)
    });
    // the emoji of the space
    let p = d.space.join(".skrynia/space.json");
    // the older layout has no such file yet
    let text = fs::read_to_string(&p).unwrap_or_else(|_| "{}".into());
    let mut v: Value = serde_json::from_str(&text).unwrap();
    v["emoji"] = json!("🌊");
    fs::write(&p, serde_json::to_string_pretty(&v).unwrap()).unwrap();
}

fn all_text(folder: &Path, lane: &str) -> String {
    let mut parts: Vec<PathBuf> = fs::read_dir(folder.join(lane)).unwrap().flatten().map(|e| e.path()).collect();
    parts.sort();
    parts.iter().map(|p| fs::read_to_string(p).unwrap()).collect()
}

// ---------------------------------------------------------------- a database from the journal alone

#[test]
fn everything_he_entered_comes_back_from_the_journal_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (a, f) = first(dir.path());
    everything(&a, &f);
    a.settle();
    // the notes of the space are files of it: the first look takes them in
    old_tree(&a.space.join("Нотатки"));
    a.look();
    a.settle();
    assert_eq!(a.settle(), 0, "nothing new to say");
    assert_eq!(a.ch().prove(a.core.writer()).unwrap(), Some(true), "the files say what the database says");

    let b = a.from_the_folder(&dir.path().join("Б"));
    same(&picture(&a), &picture(&b), "made from the journal");
    same(&places(&a), &places(&b), "made from the journal");
    // and it has nothing to add or change
    b.settle();
    same(&picture(&a), &picture(&b), "after its own check");
    let own = fs::read_dir(b.journal()).unwrap().count();
    assert!(own > 0);
    assert!(all_text(&b.journal(), "own").lines().count() <= 2, "only the word that its journal is whole");
    // a file is found where it lies
    assert!(browse::on_disk(&b.core, &f["Море/хвилі.txt"]).unwrap().starts_with(&b.space));

    // what could go to other people one day has nothing of his in it
    let shared = all_text(&a.journal(), "files");
    for his in ["Спокій", "Ольга", "Sea", "Таємниця", "Папери", "з телефона", "2021-07-14", "Прогулянка", "Морське"] {
        assert!(!shared.contains(his), "«{his}» in the part for others");
        assert!(all_text(&a.journal(), "own").contains(his), "«{his}» is not written down");
    }
    // a story is a file of the space, like a note: its words are in the file, never in the journal
    assert!(!shared.contains("Ранок"));
    assert!(shared.contains("Море/хвилі.txt") && shared.contains("🌊"));
    // every line says who; the device is in the header
    let user = a.home.user().unwrap();
    for l in all_text(&a.journal(), "own").lines().skip(1) {
        let v: Value = serde_json::from_str(l).unwrap();
        assert_eq!(v["by"], json!(user), "{l}");
    }
}

/// Files made a while ago, as those of an archive are.
fn old_tree(dir: &Path) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() {
            old_tree(&e.path());
        } else {
            old(&e.path(), 60);
        }
    }
}

/// The archive he has now: made before there were journals, everything in the database only.
#[test]
fn an_archive_from_before_goes_into_the_journal_and_can_stop_at_any_point() {
    let dir = tempfile::tempdir().unwrap();
    let space = dir.path().join("А/Архів");
    let src = dir.path().join("з телефона");
    for (name, text) in FILES {
        put(&src.join(name), text);
    }
    let f = {
        // the older layout: no journal is kept
        let core = Core::open_or_create(&space).unwrap();
        assert!(core.changes().is_none());
        let all: Vec<PathBuf> = fs::read_dir(&src).unwrap().flatten().map(|e| e.path()).collect();
        core.add_paths(&all, "", |_, _| {}).unwrap();
        let d = Device { core, home: Home::at(dir.path().join("А/home")), space: space.clone() };
        let f = files_by_name(&d.core);
        everything(&d, &f);
        f
    };
    let mut a = open(&space, &dir.path().join("А/home"));
    let before = picture(&a);
    // cut off after each few steps, and closed there
    let mut stops = 0;
    for allowed in [1, 2, 3] {
        let mut left = allowed;
        let done = a
            .ch()
            .check(a.core.writer(), &mut || {
                left -= 1;
                left >= 0
            })
            .unwrap();
        a.ch().push(a.core.writer()).unwrap();
        if done {
            break;
        }
        stops += 1;
        assert!(!skrynia_changes::is_whole(&space), "an unfinished journal is not taken for a whole one");
        a = a.again();
    }
    assert!(stops > 0);
    a.settle();
    assert!(skrynia_changes::is_whole(&space));
    same(&before, &picture(&a), "nothing in the database changed");
    assert_eq!(a.ch().prove(a.core.writer()).unwrap(), Some(true));
    let b = a.from_the_folder(&dir.path().join("Б"));
    same(&before, &picture(&b), "made from the journal");
    assert_eq!(names_on(&b, &f["Море/причал.txt"]), names_on(&a, &f["Море/причал.txt"]));
}

/// What the command line, or an older version, changed without the journal gets in at the next start.
#[test]
fn a_change_made_without_the_journal_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let (a, f) = first(dir.path());
    let sea = a.mark("Море", &[&f["Море/хвилі.txt"]], 1);
    a.settle();
    let db = a.core.writer().path().to_path_buf();
    let (space, home) = (a.space.clone(), a.home.dir().to_path_buf());
    drop(a);
    {
        // a plain connection stands for a program that does not know of the journal
        let con = Connection::open(&db).unwrap();
        skrynia_store::functions::register(&con).unwrap();
        con.execute("UPDATE labels SET name='Озеро',name_key='озеро' WHERE id=?", [&sea]).unwrap();
    }
    let a = open(&space, &home);
    a.settle();
    let b = a.from_the_folder(&dir.path().join("Б"));
    assert_eq!(names_on(&b, &f["Море/хвилі.txt"]), ["Озеро"]);
}

/// Before schema 11 the list of «Це не подія» kept the last 500 and forgot the older ones, though the journal has them.
/// They come back once, in their places, and are not taken for answers he took back.
#[test]
fn answers_an_older_version_forgot_come_back_from_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let (a, _) = first(dir.path());
    let answer = |n: usize| json!([format!("{n:064x}"), format!("{:064x}", n + 1000)]);
    a.write(move |con| {
        for n in 0..507 {
            answers::add(con, answers::NOT_EVENTS, &answer(n))?;
        }
        Ok(())
    });
    a.settle();
    let all = |d: &Device| -> Vec<Value> {
        let v = answers::value(&d.core.reader().unwrap(), answers::NOT_EVENTS).unwrap();
        v.as_array().unwrap().clone()
    };
    let before = all(&a);
    let db = a.core.writer().path().to_path_buf();
    let (space, home) = (a.space.clone(), a.home.dir().to_path_buf());
    drop(a);
    let con = Connection::open(&db).unwrap();
    con.execute("DELETE FROM user_answers WHERE rowid IN (SELECT rowid FROM user_answers WHERE what='dismissed_events' ORDER BY rowid LIMIT 7)", [])
        .unwrap();
    con.execute("DELETE FROM log_meta WHERE key='answers whole'", []).unwrap();
    drop(con);
    let a = open(&space, &home);
    let now = all(&a);
    assert_eq!(now.len(), 507);
    assert_eq!(now[7..], before[7..], "the newer ones stay last");
    assert_eq!(a.settle(), 0, "nothing new to say");
    // from now on a missing answer is one he took back
    let (about, _) = answers::element(answers::Shape::Sets, &answer(3));
    a.write(move |con| answers::take_back(con, answers::NOT_EVENTS, &about));
    a.settle();
    let b = a.from_the_folder(&dir.path().join("Б"));
    assert_eq!(all(&b).len(), 506);
}

// ---------------------------------------------------------------- two devices

/// Two devices with the same space, both settled.
fn two(dir: &Path) -> (Device, Device, BTreeMap<&'static str, String>) {
    let (a, f) = first(dir);
    a.mark("Море", &[&f["Море/хвилі.txt"], &f["Море/причал.txt"]], 1);
    a.mark("Робота", &[&f["Робота/договір.txt"]], 1);
    a.settle();
    let b = a.from_the_folder(&dir.join("Б"));
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "at the start");
    (a, b, f)
}

#[test]
fn two_devices_change_apart_and_end_with_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, f) = two(dir.path());
    let id = |n: &str| f[n].as_str();
    let label = |d: &Device, name: &str| -> String {
        d.core.reader().unwrap().query_row("SELECT id FROM labels WHERE name=? AND role='tag'", [name], |r| r.get(0)).unwrap()
    };
    // everything on one, a few different things on the other
    everything(&a, &f);
    b.mark("Літо", &[id("Море/хвилі.txt"), id("лист.txt")], 1);
    let work = label(&b, "Робота");
    slices::add_alias(&b.core, &work, "Work").unwrap();
    b.act("set_date", json!({"id": id("лист.txt"), "use": "custom", "date": "2019-03-03"}));
    no_finding(&b, "друга");
    exchange(&[&a, &b]);
    let (pa, pb) = (picture(&a), picture(&b));
    let dir = std::mem::ManuallyDrop::new(dir);
    same(&pa, &pb, &format!("after the exchange {:?}", dir.path()));
    assert!(names_on(&a, id("лист.txt")).contains(&"Літо".to_owned()));
    assert!(names_on(&b, id("Море/причал.txt")).contains(&"Море".to_owned()));
    let answers = pa["answers"].join("\n");
    assert!(answers.contains("перша") && answers.contains("друга"));
    // a third computer gets all of it from either folder
    let c = b.from_the_folder(&dir.path().join("В"));
    same(&pa, &picture(&c), "a third device");
}

#[test]
fn a_label_put_apart_from_its_removal_stays_and_the_newer_word_on_one_field_wins() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, f) = two(dir.path());
    let id = |n: &str| f[n].as_str();
    let sea: String =
        a.core.reader().unwrap().query_row("SELECT id FROM labels WHERE name='Море'", [], |r| r.get(0)).unwrap();
    // a deletes the label, b meanwhile puts it on one more file
    a.act("delete_label", json!({"id": sea}));
    b.act("mark", json!({"files": [id("лист.txt")], "label": sea, "sign": 1}));
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "delete and use");
    assert_eq!(names_on(&a, id("лист.txt")), ["Море"], "a label in use beats its deletion");
    assert_eq!(names_on(&b, id("Море/хвилі.txt")), Vec::<String>::new(), "what the deletion knew of is gone");
    // one label renamed on both: one name, on both
    a.act("rename", json!({"id": sea, "name": "Океан"}));
    b.act("rename", json!({"id": sea, "name": "Затока"}));
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "two names");
    let n = names_on(&a, id("лист.txt"));
    assert!(n == ["Океан"] || n == ["Затока"], "{n:?}");
    // so and not so
    a.act("mark", json!({"files": [id("список.txt")], "label": sea, "sign": 1}));
    b.act("mark", json!({"files": [id("список.txt")], "label": sea, "sign": -1}));
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "так and ні");
    // deleted on both: gone, and nothing brings it back
    a.act("delete_label", json!({"id": sea}));
    b.act("delete_label", json!({"id": sea}));
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "deleted twice");
    assert!(names_on(&a, id("лист.txt")).is_empty());
}

#[test]
fn one_word_typed_on_two_devices_is_one_label_and_merges_take_later_files_along() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, f) = two(dir.path());
    let id = |n: &str| f[n].as_str();
    a.mark("Відпустка", &[id("лист.txt")], 1);
    b.mark("Відпустка", &[id("список.txt")], 1);
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "one word twice");
    for d in [&a, &b] {
        let n: i64 = d
            .core
            .reader()
            .unwrap()
            .query_row("SELECT count(*) FROM labels WHERE name='Відпустка'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        assert_eq!(names_on(d, id("лист.txt")), ["Відпустка"]);
        assert_eq!(names_on(d, id("список.txt")), ["Відпустка"]);
    }
    // merged on one, used on the other
    let of = |d: &Device, n: &str| -> String {
        d.core.reader().unwrap().query_row("SELECT id FROM labels WHERE name=? AND role='tag'", [n], |r| r.get(0)).unwrap()
    };
    let (rest, work) = (of(&a, "Відпустка"), of(&a, "Робота"));
    a.act("merge", json!({"id": rest, "into_id": work}));
    b.act("mark", json!({"files": [id("Робота/рахунок.txt")], "label": rest, "sign": 1}));
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "merged and used");
    let con = a.core.reader().unwrap();
    let left: i64 = con
        .query_row("SELECT count(*) FROM user_labels WHERE file_id=?", [id("Робота/рахунок.txt")], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 1, "the file has the label that is left");
    // two merges in opposite directions apart leave one label, the same on both
    let (x, y) = (a.mark("Ікс", &[id("лист.txt")], 1), a.mark("Ігрек", &[id("список.txt")], 1));
    exchange(&[&a, &b]);
    a.act("merge", json!({"id": x, "into_id": y}));
    b.act("merge", json!({"id": y, "into_id": x}));
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "merged both ways");
    // taken back on one
    let c = a.mark("Одна", &[id("лист.txt")], 1);
    let e = a.mark("Друга", &[id("список.txt")], 1);
    exchange(&[&a, &b]);
    a.act("merge", json!({"id": c, "into_id": e}));
    exchange(&[&a, &b]);
    a.act("undo_merge", json!({"labels": [c, e]}));
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "a merge taken back");
    assert!(names_on(&b, id("лист.txt")).contains(&"Одна".to_owned()));
}

/// Notes changed on both: each field by itself.
#[test]
fn a_note_changed_on_two_devices_keeps_both_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, _) = two(dir.path());
    let sea: String =
        a.core.reader().unwrap().query_row("SELECT id FROM labels WHERE name='Море'", [], |r| r.get(0)).unwrap();
    slices::add_alias(&a.core, &sea, "Sea").unwrap();
    exchange(&[&a, &b]);
    let note = |d: &Device| -> PathBuf {
        let mut v: Vec<PathBuf> =
            fs::read_dir(d.space.join(".skrynia/labels")).unwrap().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        assert_eq!(v.len(), 1);
        v.remove(0)
    };
    // the text by hand on one, one more word on the other
    let text = fs::read_to_string(note(&a)).unwrap();
    fs::write(note(&a), format!("{text}\nПро море.\n")).unwrap();
    slices::add_alias(&b.core, &sea, "Mare").unwrap();
    exchange(&[&a, &b]);
    for d in [&a, &b] {
        let t = fs::read_to_string(note(d)).unwrap();
        assert!(t.contains("Про море.") && t.contains("Sea") && t.contains("Mare"), "{t}");
    }
}

/// Random work on three devices with random exchanges: the same picture everywhere, and from the folder alone.
#[test]
fn random_work_on_three_devices_ends_the_same() {
    let seeds = std::env::var("SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(4u64);
    let from = std::env::var("SEED_FROM").ok().and_then(|s| s.parse().ok()).unwrap_or(1u64);
    for seed in from..from + seeds {
        let dir = std::mem::ManuallyDrop::new(tempfile::tempdir().unwrap());
        let (a, f) = first(dir.path());
        a.settle();
        let b = a.from_the_folder(&dir.path().join("Б"));
        let c = a.from_the_folder(&dir.path().join("В"));
        let all = [&a, &b, &c];
        let ids: Vec<&String> = f.values().collect();
        let mut state = seed;
        let mut roll = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let words = ["Море", "Гори", "Робота", "Дім", "Літо"];
        for step in 0..80 {
            let d = all[roll(3)];
            let file = ids[roll(ids.len())].as_str();
            let labels: Vec<String> = {
                let con = d.core.reader().unwrap();
                let mut st = con.prepare("SELECT id FROM labels WHERE role='tag' ORDER BY id").unwrap();
                let v = st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
                v
            };
            // an action the archive refuses (a label that is gone, a name that is taken) is no change
            let _ = match (roll(18), labels.len()) {
                (0..=3, _) | (_, 0) => {
                    pages::act(&d.core, "mark", &json!({"files": [file], "name": words[roll(5)], "sign": if roll(4) == 0 { -1 } else { 1 }}))
                }
                (4, n) => pages::act(&d.core, "unmark", &json!({"files": [file], "label": labels[roll(n)]})),
                (5, n) => pages::act(&d.core, "rename", &json!({"id": labels[roll(n)], "name": words[roll(5)]})),
                (6, n) => pages::act(&d.core, "merge", &json!({"id": labels[roll(n)], "into_id": labels[roll(n)]})),
                (7, n) => pages::act(&d.core, "delete_label", &json!({"id": labels[roll(n)]})),
                (8, n) => {
                    let (l, w) = (roll(n), roll(5));
                    slices::add_alias(&d.core, &labels[l], &format!("{}-{w}", words[w]))
                }
                (9, _) => pages::act(&d.core, "set_date", &json!({"id": file, "use": "custom", "date": format!("20{:02}-05-01", roll(20) + 1)})),
                (10, n) => pages::act(&d.core, "label_flag", &json!({"id": labels[roll(n)], "flag": "nsfw", "on": roll(2) == 0})),
                (11, n) => {
                    // a merge, taken back at once or not at all
                    let (x, y) = (roll(n), roll(n));
                    let merged = pages::act(&d.core, "merge", &json!({"id": labels[x], "into_id": labels[y]}));
                    if merged.is_ok() && roll(2) == 0 {
                        if roll(2) == 0 {
                            d.settle();
                        }
                        pages::act(&d.core, "undo_merge", &json!({"labels": [labels[x], labels[y]]}))
                    } else {
                        merged
                    }
                }
                (12, n) => {
                    let (x, y, act) = (roll(n), roll(n), ["part", "distinct"][roll(2)]);
                    if x == y {
                        continue;
                    }
                    pages::act(&d.core, "label_pair", &json!({"a": labels[x], "b": labels[y], "act": act, "name": ""}))
                }
                (13, n) => pages::act(&d.core, "drop", &json!({"files": [file], "label": labels[roll(n)]})),
                (14, n) => {
                    let word = |d: &Device, l: &str| -> Option<String> {
                        let con = d.core.reader().unwrap();
                        con.query_row("SELECT alias FROM label_aliases WHERE label_id=? LIMIT 1", [l], |r| r.get(0)).ok()
                    };
                    let l = &labels[roll(n)];
                    match word(d, l) {
                        Some(w) => slices::remove_alias(&d.core, l, &w),
                        None => Ok(json!({})),
                    }
                }
                (15, _) => {
                    let name = words[roll(5)];
                    let f = FaceRef { file: file.to_owned(), index: roll(3), bbox: [0.1, 0.2, 0.3, 0.4] };
                    d.write(move |con| {
                        let l = people::name_faces(con, std::slice::from_ref(&f), name)?;
                        if f.index == 2 {
                            people::not_person(con, &f, &l)?;
                        }
                        Ok(())
                    });
                    Ok(json!({}))
                }
                _ => {
                    let (x, y) = (roll(3), roll(3));
                    if x != y {
                        all[x].settle();
                        carry(all[x], all[y]);
                        all[y].settle();
                    }
                    Ok(json!({}))
                }
            };
            if step == 40 {
                exchange(&all);
            }
        }
        exchange(&all);
        same(&picture(&a), &picture(&b), &format!("seed {seed}, one and two, {:?}", dir.path()));
        same(&picture(&a), &picture(&c), &format!("seed {seed}, one and three, {:?}", dir.path()));
        let e = c.from_the_folder(&dir.path().join("Г"));
        let (mut pa, mut pe) = (picture(&a), picture(&e));
        // which of two equal answers to «чи це дублі» was first is of no use to anyone
        pa.remove("journal page");
        pe.remove("journal page");
        same(&pa, &pe, &format!("seed {seed}, from the folder, {:?}", dir.path()));
        drop(std::mem::ManuallyDrop::into_inner(dir));
    }
}

// ---------------------------------------------------------------- damage

#[test]
fn a_cut_or_damaged_end_is_written_again_and_others_wait_for_the_whole_line() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, f) = two(dir.path());
    let id = |n: &str| f[n].as_str();
    a.mark("Гори", &[id("лист.txt")], 1);
    a.settle();
    let part = a.journal().join("own/000001.jsonl");
    let whole = fs::read(&part).unwrap();
    // half a line reaches b: it takes what is whole and waits
    let half = book::dir(&b.space).join(a.journal().file_name().unwrap()).join("own/000001.jsonl");
    carry(&a, &b);
    fs::write(&half, &whole[..whole.len() - 20]).unwrap();
    b.settle();
    carry(&a, &b);
    b.settle();
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "after half a line");
    // a's own file is cut, then filled with zeros at its end, then gone: it writes the rest again
    for damaged in [whole[..whole.len() / 2].to_vec(), [&whole[..whole.len() - 50], &[0u8; 50][..]].concat(), Vec::new()] {
        if damaged.is_empty() {
            fs::remove_file(&part).unwrap();
        } else {
            fs::write(&part, &damaged).unwrap();
        }
        a.settle();
        assert!(fs::read(&part).unwrap().starts_with(&whole), "the file is whole again");
    }
    assert_eq!(a.ch().prove(a.core.writer()).unwrap(), Some(true));
}

/// The device's data came from a backup: the journal's files go on past it, and it takes them in.
#[test]
fn an_older_database_catches_up_with_its_own_journal() {
    let dir = tempfile::tempdir().unwrap();
    let (a, f) = first(dir.path());
    a.mark("Море", &[&f["Море/хвилі.txt"]], 1);
    a.settle();
    let (space, home) = (a.space.clone(), a.home.dir().to_path_buf());
    drop(a);
    let backup = dir.path().join("копія home");
    copy_tree(&home, &backup);
    let a = open(&space, &home);
    let sea = a.mark("Море", &[&f["Море/причал.txt"]], 1);
    a.act("rename", json!({"id": sea, "name": "Океан"}));
    a.mark("Гори", &[&f["лист.txt"]], 1);
    a.settle();
    let later = picture(&a);
    drop(a);
    fs::remove_dir_all(&home).unwrap();
    copy_tree(&backup, &home);
    let a = open(&space, &home);
    assert_eq!(names_on(&a, &f["Море/причал.txt"]), Vec::<String>::new());
    a.settle();
    same(&later, &picture(&a), "after the backup");
    // and it goes on under its own name
    a.mark("Гори", &[&f["список.txt"]], 1);
    a.settle();
    assert_eq!(book::all(&space).len(), 1);
    assert_eq!(a.ch().prove(a.core.writer()).unwrap(), Some(true));
}

/// The whole computer was copied: two devices with one id. One of them goes on under a new one.
#[test]
fn a_copied_computer_becomes_a_device_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let (a, f) = first(dir.path());
    a.mark("Море", &[&f["Море/хвилі.txt"]], 1);
    a.settle();
    let (space, home) = (a.space.clone(), a.home.dir().to_path_buf());
    drop(a);
    copy_tree(&home, &dir.path().join("Б/home"));
    copy_tree(&space, &dir.path().join("Б/Архів"));
    // the other computer does not see this one's folder
    let away = dir.path().join("А/тут немає");
    fs::rename(&space, &away).unwrap();
    let b = open(&dir.path().join("Б/Архів"), &dir.path().join("Б/home"));
    fs::rename(&away, &space).unwrap();
    let a = open(&space, &home);
    assert_eq!(a.writer_id(), b.writer_id());
    a.mark("Гори", &[&f["лист.txt"]], 1);
    b.mark("Ліс", &[&f["список.txt"]], 1);
    a.settle();
    b.settle();
    // a's journal reaches b's folder over b's own file of the same name
    copy_tree(&a.journal(), &b.journal());
    b.settle();
    assert_ne!(a.writer_id(), b.writer_id());
    exchange(&[&a, &b]);
    same(&picture(&a), &picture(&b), "the copied computer");
    assert_eq!(names_on(&a, &f["список.txt"]), ["Ліс"]);
    assert_eq!(names_on(&b, &f["лист.txt"]), ["Гори"]);
}

// ---------------------------------------------------------------- changes made in the folder

#[test]
fn what_he_does_in_the_folder_is_seen_and_his_labels_go_along() {
    let dir = tempfile::tempdir().unwrap();
    let (a, f) = first(dir.path());
    let id = |n: &str| f[n].clone();
    let (waves, pier, deal, letter) =
        (id("Море/хвилі.txt"), id("Море/причал.txt"), id("Робота/договір.txt"), id("лист.txt"));
    a.mark("Море", &[&waves, &pier], 1);
    a.mark("Папери", &[&deal, &letter], 1);
    a.act("set_date", json!({"id": deal, "use": "custom", "date": "2021-07-14"}));
    a.settle();
    let root = a.space.join("Оригінали");
    assert_eq!(a.look(), Found::default(), "nothing was changed yet");
    assert_eq!(a.look(), Found::default());

    // renamed, and moved into a new folder
    fs::rename(root.join("Море/хвилі.txt"), root.join("Море/ранок.txt")).unwrap();
    fs::create_dir_all(root.join("Старе")).unwrap();
    fs::rename(root.join("Море/причал.txt"), root.join("Старе/причал.txt")).unwrap();
    let r = a.look();
    assert_eq!((r.moved, r.new, r.missing), (2, 0, 0), "{r:?}");
    assert_eq!(browse::on_disk(&a.core, &waves).unwrap(), root.join("Море/ранок.txt"));
    assert_eq!(browse::on_disk(&a.core, &pier).unwrap(), root.join("Старе/причал.txt"));
    assert_eq!(names_on(&a, &pier), ["Море"]);

    // a whole folder renamed
    fs::rename(root.join("Робота"), root.join("Справи")).unwrap();
    assert_eq!(a.look().moved, 2);

    // edited in another program: his words go along to the new content
    let p = root.join("Справи/договір.txt");
    old(&p, 0);
    put(&p, "договір оренди, підписаний");
    let r = a.look();
    assert_eq!((r.changed, r.new, r.missing), (1, 0, 0), "{r:?}");
    let new = sha("договір оренди, підписаний");
    assert_eq!(names_on(&a, &new), ["Папери"]);
    let con = a.core.reader().unwrap();
    let date: String = con
        .query_row("SELECT date FROM user_facts WHERE file_id=?", [&new], |r| r.get(0))
        .unwrap();
    assert!(date.starts_with("2021-07-14"));
    drop(con);

    // a new file, and one that is gone
    put(&root.join("Справи/новий.txt"), "щось нове");
    fs::rename(root.join("лист.txt"), dir.path().join("лист.txt")).unwrap();
    let r = a.look();
    assert_eq!((r.new, r.missing), (1, 1), "{r:?}");
    let o = browse::overview(&a.core).unwrap();
    assert_eq!(o["trashed"], 0, "a missing file is not in the bin: {o}");
    let trash = pages::page(&a.core, "trash", &json!({})).unwrap();
    assert!(!trash.to_string().contains(&letter), "{trash}");
    a.settle();
    assert_eq!(a.settle(), 0);

    // nothing of it is written as his doing, and his words that went along are still his
    let shared = all_text(&a.journal(), "files");
    let last: Value = serde_json::from_str(shared.lines().last().unwrap()).unwrap();
    assert_eq!(last["by"], Value::Null, "{last}");
    let user = a.home.user().unwrap();
    let carried = all_text(&a.journal(), "own")
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|e| e["on"] == "mark" && e["id"].as_str().is_some_and(|i| i.ends_with(&new)))
        .expect("the label on the new content is written down");
    assert_eq!((&carried["by"], &carried["auto"]), (&json!(user), &json!(true)));

    // it comes back: with its labels
    fs::rename(dir.path().join("лист.txt"), root.join("Справи/лист.txt")).unwrap();
    let r = a.look();
    assert_eq!(r.back, 1, "{r:?}");
    assert_eq!(names_on(&a, &letter), ["Папери"]);
    assert_eq!(browse::on_disk(&a.core, &letter).unwrap(), root.join("Справи/лист.txt"));
    a.settle();

    // the page says it in words
    let page = pages::page(&a.core, "journal", &json!({})).unwrap().to_string();
    for w in ["перенесено в теці", "змінено в теці", "зникло з теки", "повернулось у теку", "нове в теці"] {
        assert!(page.contains(w), "{w}: {page}");
    }
    // and another device makes the same of the folder
    let b = a.from_the_folder(&dir.path().join("Б"));
    same(&places(&a), &places(&b), "from the folder");
    same(&picture(&a), &picture(&b), "from the folder");
}

/// Скриня erases a file from the bin by itself: the journal has it as nobody's doing, what he said of the file stays, and
/// on another device nothing is erased.
#[test]
fn an_emptied_bin_is_nobodys_doing_and_takes_nothing_from_another_device() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, f) = two(dir.path());
    let letter = f["лист.txt"].clone();
    let bin = |d: &Device| d.space.join("Оригінали/.trash/лист.txt");
    a.mark("Листи", &[&letter], 1);
    exchange(&[&a, &b]);
    for d in [&a, &b] {
        d.act("trash", json!({"files": [letter], "how": "key"}));
        assert!(bin(d).is_file());
    }
    exchange(&[&a, &b]);
    let empty = |d: &Device| emptying::run(d.core.writer(), &mut || true).unwrap().files;
    assert_eq!((empty(&a), empty(&b)), (0, 0));
    a.write(|con| Ok(con.execute("UPDATE bin_stays SET begun=begun-31*86400", [])?));
    assert_eq!(empty(&a), 1);
    assert!(!bin(&a).exists());
    a.settle();
    let shared = all_text(&a.journal(), "files");
    let last: Value = serde_json::from_str(shared.lines().last().unwrap()).unwrap();
    assert_eq!((&last["on"], &last["by"], &last["auto"]), (&json!("item"), &Value::Null, &json!(true)), "{last}");
    let set = &last["set"];
    assert!(set["gone"].is_string() && set.get("bin") == Some(&Value::Null) && set.get("lies") == Some(&Value::Null), "{last}");
    // putting it there was his
    let user = a.home.user().unwrap();
    let his = shared.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).find(|e| e["set"]["lies"].is_string()).unwrap();
    assert_eq!((&his["by"], &his["set"]["bin"].is_string()), (&json!(user), &true), "{his}");
    // the look at the folder has nothing to add, and the journal is whole
    a.look();
    assert_eq!(a.look(), Found::default());
    a.settle();
    assert_eq!(a.ch().prove(a.core.writer()).unwrap(), Some(true));

    // on the other device it still lies in the bin, and he takes it out
    exchange(&[&a, &b]);
    assert!(bin(&b).is_file());
    assert_eq!(empty(&b), 0);
    b.act("restore", json!({"files": [letter]}));
    assert!(b.space.join("Оригінали/лист.txt").is_file());
    b.settle();
    b.look();
    assert_eq!(names_on(&b, &letter), ["Листи"]);
    assert_eq!(browse::on_disk(&b.core, &letter).unwrap(), b.space.join("Оригінали/лист.txt"));

    // a new computer with the folder of the first has everything but the file, and it comes back with its label
    let c = a.from_the_folder(&dir.path().join("В"));
    same(&picture(&a), &picture(&c), "from the folder after the bin was emptied");
    for d in [&a, &c] {
        put(&d.space.join("Оригінали/знов тут.txt"), "привіт, як справи");
        d.look();
        assert_eq!(names_on(d, &letter), ["Листи"]);
        assert_eq!(browse::on_disk(&d.core, &letter).unwrap(), d.space.join("Оригінали/знов тут.txt"));
    }
}

/// He moves files out of the bin's folder by hand, one back to its place and one to another folder: they are his files
/// again, with their labels, and nothing erases them.
#[test]
fn files_he_takes_out_of_the_bins_folder_by_hand_are_back() {
    let dir = tempfile::tempdir().unwrap();
    let (a, f) = first(dir.path());
    let (letter, list) = (f["лист.txt"].clone(), f["список.txt"].clone());
    a.mark("Папери", &[&letter, &list], 1);
    a.act("trash", json!({"files": [letter, list], "how": "key"}));
    a.settle();
    a.look();
    let empty = || emptying::run(a.core.writer(), &mut || true).unwrap();
    assert_eq!(empty().files, 0);
    a.write(|con| Ok(con.execute("UPDATE bin_stays SET begun=begun-31*86400", [])?));
    let root = a.space.join("Оригінали");
    fs::rename(root.join(".trash/лист.txt"), root.join("лист.txt")).unwrap();
    fs::rename(root.join(".trash/список.txt"), root.join("Море/мій список.txt")).unwrap();
    // whatever comes first, the look at the folder or the look at the bin
    for _ in 0..3 {
        assert_eq!(empty().files, 0);
        a.look();
    }
    for (id, place) in [(&letter, "лист.txt"), (&list, "Море/мій список.txt")] {
        assert_eq!(browse::on_disk(&a.core, id).unwrap(), root.join(place));
        assert_eq!(names_on(&a, id), ["Папери"]);
    }
    assert_eq!(browse::overview(&a.core).unwrap()["trashed"], 0);
    a.settle();
    assert_eq!(a.look(), Found::default());
}

/// A file moved right after it was added is too fresh to be read: nothing is called missing meanwhile.
#[test]
fn a_fresh_file_that_moved_is_not_missing() {
    let dir = tempfile::tempdir().unwrap();
    let (a, _) = first(dir.path());
    a.settle();
    a.look();
    let src = dir.path().join("ще/квиток.txt");
    put(&src, "потяг о 7:15");
    a.core.add_paths(std::slice::from_ref(&src), "", |_, _| {}).unwrap();
    a.look();
    let root = a.space.join("Оригінали");
    old(&root.join("квиток.txt"), 0);
    fs::rename(root.join("квиток.txt"), root.join("Море/квиток.txt")).unwrap();
    assert_eq!(a.look(), Found::default(), "not read yet, and not missing");
    old(&root.join("Море/квиток.txt"), 5);
    let r = a.look();
    assert_eq!((r.moved, r.missing, r.new), (1, 0, 0), "{r:?}");
}

/// A disk that is not connected is not a word of his.
#[test]
fn a_folder_that_is_not_there_loses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (a, f) = first(dir.path());
    a.mark("Море", &[&f["Море/хвилі.txt"]], 1);
    a.settle();
    a.look();
    let before = places(&a);
    let root = a.space.join("Оригінали");
    let away = dir.path().join("диск");
    fs::rename(&root, &away).unwrap();
    assert_eq!(a.look(), Found::default());
    // an empty folder in its place is the same
    fs::create_dir_all(&root).unwrap();
    assert_eq!(a.look(), Found::default());
    fs::remove_dir(&root).unwrap();
    fs::rename(&away, &root).unwrap();
    assert_eq!(a.look(), Found::default());
    same(&before, &places(&a), "the disk is back");
}

/// Скриня's own work with files is not taken for changes made by hand.
#[test]
fn the_bin_copies_and_links_are_known_places() {
    let dir = tempfile::tempdir().unwrap();
    let (a, f) = first(dir.path());
    a.look();
    let list = f["список.txt"].clone();
    // the same file added once more: he keeps both
    let src = dir.path().join("ще/список.txt");
    put(&src, "хліб, молоко");
    let s = a.core.add_paths(std::slice::from_ref(&src), "Дім", |_, _| {}).unwrap();
    for q in s["questions"].as_array().unwrap().clone() {
        conflicts::answer(&a.core, &q, "copy").or_else(|_| conflicts::answer(&a.core, &q, "both")).unwrap();
    }
    a.act("trash", json!({"files": [f["лист.txt"]], "how": ""}));
    let r = a.look();
    assert_eq!((r.moved, r.new, r.missing, r.back), (0, 0, 0, 0), "{r:?}");
    a.act("restore", json!({"files": [f["лист.txt"]]}));
    let r = a.look();
    assert_eq!((r.moved, r.new, r.missing, r.back), (0, 0, 0, 0), "{r:?}");
    a.settle();
    let b = a.from_the_folder(&dir.path().join("Б"));
    same(&places(&a), &places(&b), "copies and the bin");
    assert!(browse::on_disk(&b.core, &list).unwrap().is_file());
}

// ---------------------------------------------------------------- the format

/// The journal is read by eye: a header, then one line for each change.
#[test]
fn the_files_are_plain_lines() {
    let dir = tempfile::tempdir().unwrap();
    let (a, f) = first(dir.path());
    a.mark("Море", &[&f["Море/хвилі.txt"], &f["Море/причал.txt"]], 1);
    a.settle();
    for lane in line::LANES {
        let text = all_text(&a.journal(), lane);
        let head: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!((&head["skrynia"], &head["v"], &head["lane"]), (&json!("journal"), &json!(1), &json!(lane)));
        for (i, l) in text.lines().skip(1).enumerate() {
            let v: Value = serde_json::from_str(l).unwrap();
            assert_eq!(v["n"], json!(i + 1), "no gaps");
        }
    }
    // one act on two files is one line
    let own = all_text(&a.journal(), "own");
    let marks: Vec<&str> = own.lines().filter(|l| l.contains("\"on\":\"mark\"")).collect();
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert!(a.journal().file_name().unwrap().to_str().unwrap().ends_with(line::short(&a.writer_id())));
}

/// How long a large archive takes (docs/journal.md, section 8): `cargo test --release -- --ignored large --nocapture`.
#[test]
#[ignore = "takes a minute; run it by itself for the numbers"]
fn large_archive() {
    use std::time::Instant;
    const N: usize = 100_000;
    let dir = tempfile::tempdir().unwrap();
    let (a, _) = first(dir.path());
    let labels: Vec<String> = (0..200).map(|i| a.mark(&format!("Мітка {i}"), &[&sha(FILES[0].1)], 1)).collect();
    a.write(move |con| {
        let vid: i64 = con.query_row("SELECT id FROM volumes LIMIT 1", [], |r| r.get(0))?;
        for i in 0..N {
            let id = format!("{i:064x}");
            con.prepare_cached(
                "INSERT INTO files(id,size,ext,sniffed,kind,owner_id,added_at) VALUES(?,?,'.jpg','jpg','image',1,'2024-01-01T00:00:00+02:00')",
            )?
            .execute(rusqlite::params![id, i as i64])?;
            con.prepare_cached("INSERT INTO locations(file_id,volume_id,rel_path) VALUES(?,?,?)")?
                .execute(rusqlite::params![id, vid, format!("Фото/{}/IMG_{i}.jpg", i / 500)])?;
            con.prepare_cached("INSERT INTO user_labels(file_id,label_id,user_id,yes,how,at) VALUES(?,?,1,1,'set','2024-01-02T00:00:00+02:00')")?
                .execute(rusqlite::params![id, labels[i % labels.len()]])?;
        }
        Ok(())
    });
    let t = Instant::now();
    a.settle();
    eprintln!("everything written down and put into the files: {:?}", t.elapsed());
    let t = Instant::now();
    a.settle();
    eprintln!("a check at the start with nothing new: {:?}", t.elapsed());
    let t = Instant::now();
    assert_eq!(a.ch().prove(a.core.writer()).unwrap(), Some(true));
    eprintln!("read back from the files and compared: {:?}", t.elapsed());
    let size: u64 = line::LANES
        .iter()
        .flat_map(|l| fs::read_dir(a.journal().join(l)).unwrap().flatten())
        .map(|e| e.metadata().unwrap().len())
        .sum();
    eprintln!("the journal: {} MB", size / 1_000_000);
    let t = Instant::now();
    a.mark("Мітка 7", &[&sha(FILES[1].1)], 1);
    eprintln!("one label with the journal kept: {:?}", t.elapsed());
    let t = Instant::now();
    let b = a.from_the_folder(&dir.path().join("Б"));
    eprintln!("a database made from the journal: {:?}", t.elapsed());
    drop(b);
}

/// Read every file of the queue, as the background work does.
fn read_files(d: &Device) {
    let opt = skrynia_app_core::work::parse_options(&d.core.store, &d.core.tools());
    let stop = std::sync::atomic::AtomicBool::new(false);
    skrynia_parse::parse::run_queue(d.core.writer(), &d.core.reader().unwrap(), &opt, None, &stop, |_, _| {}).unwrap();
}

#[test]
fn an_answer_from_another_device_is_the_base_here_too() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("з ноута/код");
    put(&src.join("Cargo.toml"), "[package]\nname = \"міст\"");
    put(&src.join("опис.txt"), "що робить міст");
    let a = open(&dir.path().join("А/Архів"), &dir.path().join("А/home"));
    a.core.add_paths(&[src], "", |_, _| {}).unwrap();
    old_tree(&a.space.join("Оригінали"));
    a.settle();
    let b = a.from_the_folder(&dir.path().join("Б"));
    let projects = |d: &Device| -> (i64, i64) {
        let con = d.core.reader().unwrap();
        con.query_row(
            "SELECT (SELECT count(*) FROM labels WHERE json_extract(properties,'$.project_root') IS NOT NULL),
             (SELECT count(*) FROM files WHERE json_extract(extra,'$.project') IS NOT NULL)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    };
    read_files(&a);
    read_files(&b);
    assert_eq!((projects(&a), projects(&b)), ((1, 2), (1, 2)), "each found the project by itself");
    let label: String = a
        .core
        .reader()
        .unwrap()
        .query_row("SELECT id FROM labels WHERE json_extract(properties,'$.project_root') IS NOT NULL", [], |r| r.get(0))
        .unwrap();
    a.act("project", json!({"id": label, "yes": false}));
    exchange(&[&a, &b]);
    read_files(&a);
    read_files(&b);
    assert_eq!((projects(&a), projects(&b)), ((0, 0), (0, 0)));
    exchange(&[&a, &b]);
    assert_eq!((projects(&a), projects(&b)), ((0, 0), (0, 0)), "and it does not come back");
}
