//! Two layers (docs/layers.md): what the user said is the base, what the archive works out is built on it.
//! The archive works with no answer at all; an answer counts the same whether it came before the archive's
//! work or after it; and the archive's work, however often it runs, never changes an answer.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

use rusqlite::Connection;
use serde_json::{json, Value};
use skrynia_app_core::{pages, work, Core};
use skrynia_faces::people::{self, FaceRef};
use skrynia_parse::parse;
use skrynia_store::{queue, Priority};

const FILES: [(&str, &str); 6] = [
    ("Море/2021-07-14 хвилі.txt", "хвилі на світанку"),
    ("Море/2021-07-14 причал.txt", "старий причал"),
    ("Робота/договір.txt", "договір оренди"),
    ("Робота/ключі.txt", "password: Xk29fjs81LqpZ7\nлогін адмін"),
    ("код/Cargo.toml", "[package]\nname = \"міст\""),
    ("код/опис.txt", "що робить міст"),
];

struct Space {
    _dir: tempfile::TempDir,
    core: Core,
    ids: BTreeMap<&'static str, String>,
}

impl Space {
    /// The six files, added and not read yet.
    fn new() -> Space {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("звідки");
        for (name, text) in FILES {
            let p = src.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, text).unwrap();
            // one time for every file and test: it is the date of a file that has no other
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
            fs::File::options().write(true).open(&p).unwrap().set_modified(at).unwrap();
        }
        let core = Core::open_or_create(&dir.path().join("Архів")).unwrap();
        let all: Vec<PathBuf> = fs::read_dir(&src).unwrap().flatten().map(|e| e.path()).collect();
        let s = core.add_paths(&all, "", |_, _| {}).unwrap();
        assert_eq!(s["new"], 6, "{s}");
        let ids = FILES
            .iter()
            .map(|(name, _)| (*name, skrynia_import::import::sha256_file(&src.join(name)).unwrap()))
            .collect();
        Space { _dir: dir, core, ids }
    }

    fn id(&self, name: &str) -> String {
        self.ids[name].clone()
    }

    fn act(&self, name: &str, args: Value) -> Value {
        pages::act(&self.core, name, &args).unwrap_or_else(|e| panic!("{name} {args}: {e}"))
    }

    fn write<T: Send + 'static>(&self, f: impl FnOnce(&Connection) -> skrynia_store::Result<T> + Send + 'static) -> T {
        self.core.writer().submit(Priority::User, f).wait().unwrap()
    }

    fn mark(&self, name: &str, files: &[&str], sign: i64) -> String {
        let files: Vec<String> = files.iter().map(|f| self.id(f)).collect();
        self.act("mark", json!({"files": files, "name": name, "sign": sign}))["label"].as_str().unwrap().to_owned()
    }

    /// Everything the archive does by itself: each file read again from the start, then the grouping, the
    /// checks of labels and the suggestions.
    fn archive_works(&self) {
        self.write(|con| {
            let ids: Vec<String> =
                con.prepare("SELECT id FROM files")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            for id in ids {
                queue::enqueue(con, "parse", &id, None, 5)?;
            }
            Ok(())
        });
        let opt = work::parse_options(&self.core.store, &self.core.tools());
        let c = parse::run_queue(
            self.core.writer(),
            &self.core.reader().unwrap(),
            &opt,
            None,
            &AtomicBool::new(false),
            |_, _| {},
        )
        .unwrap();
        assert_eq!((c.ok, c.error), (6, 0), "{c:?}");
        skrynia_review::background::run(self.core.writer(), &AtomicBool::new(false)).unwrap();
    }

    fn rows(&self, sql: &str) -> Vec<String> {
        let con = self.core.reader().unwrap();
        let mut st = con.prepare(sql).unwrap();
        let n = st.column_count();
        let mut v: Vec<String> = st
            .query_map([], |r| {
                (0..n)
                    .map(|i| {
                        Ok(match r.get_ref(i)? {
                            rusqlite::types::ValueRef::Null => "∅".into(),
                            rusqlite::types::ValueRef::Integer(x) => x.to_string(),
                            rusqlite::types::ValueRef::Real(x) => format!("{x:.4}"),
                            rusqlite::types::ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned(),
                            rusqlite::types::ValueRef::Blob(b) => format!("{b:?}"),
                        })
                    })
                    .collect::<rusqlite::Result<Vec<String>>>()
                    .map(|c| c.join(" | "))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        v.sort();
        v
    }

    fn one(&self, sql: &str) -> String {
        let mut v = self.rows(sql);
        assert_eq!(v.len(), 1, "{sql}: {v:?}");
        v.remove(0)
    }

    fn date(&self, name: &str) -> String {
        self.one(&format!("SELECT taken_at,date_source FROM files WHERE id='{}'", self.id(name)))
    }

    /// The archive's labels on a file, by facet.
    fn month(&self, name: &str) -> Vec<String> {
        self.rows(&format!(
            "SELECT l.name FROM label_statements s JOIN label_details l ON l.id=s.label_id JOIN label_details p ON p.id=l.parent_id
             WHERE p.name='Дата' AND s.source='signal' AND s.file_id='{}'",
            self.id(name)
        ))
    }

    /// All he said, wherever it is kept.
    fn his(&self) -> Vec<String> {
        let mut v = Vec::new();
        for sql in [
            "SELECT 'mark',l.name,u.file_id,u.yes,u.how,u.at FROM user_labels u JOIN labels l ON l.id=u.label_id",
            "SELECT 'carried',* FROM user_carried",
            "SELECT 'faces',* FROM user_faces",
            "SELECT 'fact',* FROM user_facts",
            "SELECT 'label',* FROM user_label_facts",
            "SELECT 'alias',label_id,alias FROM label_aliases",
            "SELECT 'answer',* FROM user_answers",
            "SELECT 'decision',id,action,files,label_uuids FROM decisions",
        ] {
            v.extend(self.rows(sql));
        }
        v
    }

    /// All the archive has on the files, with nothing that depends on when it was done.
    fn picture(&self) -> Vec<String> {
        let mut v = self.rows(
            "SELECT s.file_id,coalesce(p.name,''),l.name,s.source,s.model,s.sign,s.attribution FROM label_statements s
             JOIN label_details l ON l.id=s.label_id LEFT JOIN label_details p ON p.id=l.parent_id",
        );
        v.extend(self.rows("SELECT id,taken_at,date_source,sensitive,json_extract(extra,'$.project') FROM files"));
        v
    }
}

fn face(file: &str, i: usize) -> FaceRef {
    FaceRef { file: file.to_owned(), index: i, bbox: [10.0 + 100.0 * i as f32, 20.0, 50.0, 50.0] }
}

const WAVES: &str = "Море/2021-07-14 хвилі.txt";
const PIER: &str = "Море/2021-07-14 причал.txt";
const DEAL: &str = "Робота/договір.txt";
const KEYS: &str = "Робота/ключі.txt";
const ABOUT: &str = "код/опис.txt";

fn sensitive_label(con: &Connection) -> rusqlite::Result<String> {
    con.query_row("SELECT id FROM labels WHERE role='service' AND name='Чутливе'", [], |r| r.get(0))
}

/// «Чутливе» or not, said of one file.
fn say_sensitive(s: &Space, name: &str, yes: bool) {
    let file = s.id(name);
    s.write(move |con| {
        skrynia_store::labels::label_id(con, "service", "Чутливе", None, None, None, skrynia_store::labels::Scope::Own)?;
        let l = sensitive_label(con)?;
        let sign = if yes { 1 } else { -1 };
        skrynia_review::actions::mark(con, None, &[file], skrynia_review::actions::Target::Id(&l), "tag", sign, false)
            .unwrap();
        Ok(())
    });
}

/// One of each thing he can say.
fn he_speaks(s: &Space) {
    s.mark("Море", &[WAVES, PIER], 1);
    s.mark("Море", &[DEAL], -1);
    s.mark("Папери", &[DEAL, KEYS], 1);
    s.act("set_date", json!({"id": s.id(WAVES), "use": "custom", "date": "2019-03-08"}));
    s.act("set_date", json!({"id": s.id(DEAL), "use": "custom", "date": "2018-01-02"}));
    say_sensitive(s, KEYS, false);
    say_sensitive(s, DEAL, true);
    let (a, b) = (s.id(WAVES), s.id(PIER));
    s.write(move |con| {
        let olha = people::name_faces(con, &[face(&a, 0), face(&b, 0)], "Ольга")?;
        people::not_person(con, &face(&b, 1), &olha)
    });
}

#[test]
fn the_archive_works_with_no_answer_at_all() {
    let s = Space::new();
    s.archive_works();
    assert_eq!(s.date(WAVES), "2021-07-14T12:00:00 | filename");
    assert_eq!(s.month(WAVES), ["2021-07"]);
    assert_eq!(s.one(&format!("SELECT sensitive FROM files WHERE id='{}'", s.id(KEYS))), "1");
    assert_eq!(s.rows("SELECT name FROM label_details WHERE json_extract(extra,'$.project_root') IS NOT NULL"), ["код"]);
    assert!(s.rows("SELECT * FROM user_labels").is_empty(), "nothing the archive found is his word");
    assert!(s.rows("SELECT * FROM decisions").is_empty());
    let first = s.picture();
    s.archive_works();
    assert_eq!(first, s.picture(), "the same work gives the same picture");
}

#[test]
fn the_archives_work_never_changes_what_he_said() {
    let s = Space::new();
    s.archive_works();
    he_speaks(&s);
    let said = s.his();
    assert!(said.len() > 12, "{said:#?}");
    for _ in 0..2 {
        s.archive_works();
        assert_eq!(said, s.his());
    }
}

#[test]
fn an_answer_counts_the_same_before_and_after_the_archives_work() {
    let (before, after) = (Space::new(), Space::new());
    he_speaks(&before);
    before.archive_works();
    after.archive_works();
    he_speaks(&after);
    after.archive_works();
    let (a, b) = (before.picture(), after.picture());
    let only = |x: &[String], y: &[String]| -> Vec<String> { x.iter().filter(|i| !y.contains(i)).cloned().collect() };
    assert!(a == b, "only before: {:#?}\nonly after: {:#?}", only(&a, &b), only(&b, &a));
}

#[test]
fn his_date_is_the_base_and_the_archives_own_comes_back_without_it() {
    let s = Space::new();
    s.archive_works();
    s.act("set_date", json!({"id": s.id(WAVES), "use": "custom", "date": "2019-03-08"}));
    assert_eq!(s.date(WAVES), "2019-03-08T00:00:00 | user", "at once, not after the next reading");
    s.archive_works();
    assert_eq!(s.date(WAVES), "2019-03-08T00:00:00 | user");
    assert_eq!(s.month(WAVES), ["2019-03"], "what is built on the date follows his");
    let own = s.one(&format!("SELECT json_extract(extra,'$.date_filename') FROM files WHERE id='{}'", s.id(WAVES)));
    assert_eq!(own, "2021-07-14T12:00:00", "the archive's own date stays beside it");
    s.act("set_date", json!({"id": s.id(WAVES), "use": "clear"}));
    s.archive_works();
    assert_eq!(s.date(WAVES), "2021-07-14T12:00:00 | filename");
    assert_eq!(s.month(WAVES), ["2021-07"]);
}

#[test]
fn his_word_on_sensitive_stands_over_what_is_found_in_the_text() {
    let s = Space::new();
    s.archive_works();
    say_sensitive(&s, KEYS, false);
    say_sensitive(&s, DEAL, true);
    for _ in 0..2 {
        let on = |n: &str| s.one(&format!("SELECT sensitive FROM files WHERE id='{}'", s.id(n)));
        assert_eq!((on(KEYS), on(DEAL)), ("0".into(), "1".into()));
        s.archive_works();
    }
}

#[test]
fn a_folder_he_called_just_a_folder_is_not_made_a_project_again() {
    let s = Space::new();
    s.archive_works();
    let label = s.one("SELECT id FROM label_details WHERE json_extract(extra,'$.project_root') IS NOT NULL");
    s.act("project", json!({"id": label, "yes": false}));
    s.archive_works();
    let found = s.rows("SELECT name FROM label_details WHERE json_extract(extra,'$.project_root') IS NOT NULL");
    assert!(found.is_empty(), "«Це просто папка» was forgotten: {found:?}");
    assert_eq!(
        s.one(&format!("SELECT json_extract(extra,'$.project') FROM files WHERE id='{}'", s.id(ABOUT))),
        "∅",
        "its files are ordinary files again"
    );
}

#[test]
fn a_folder_he_called_a_project_stays_one() {
    let s = Space::new();
    s.archive_works();
    let label = s.one("SELECT id FROM label_details WHERE json_extract(extra,'$.project_root') IS NOT NULL");
    s.act("project", json!({"id": label, "yes": true}));
    s.archive_works();
    assert_eq!(s.one("SELECT id,json_extract(extra,'$.sure') FROM label_details WHERE json_extract(extra,'$.project_root') IS NOT NULL"), format!("{label} | 1"));
}

/// Found by this very check: a project he gave another name came back under its old one, as a second label.
#[test]
fn a_renamed_project_is_not_made_again_under_its_old_name() {
    let s = Space::new();
    s.archive_works();
    let label = s.one("SELECT id FROM label_details WHERE json_extract(extra,'$.project_root') IS NOT NULL");
    s.act("rename", json!({"id": label, "name": "Міст"}));
    s.archive_works();
    let now = s.rows("SELECT id,name FROM label_details WHERE json_extract(extra,'$.project_root') IS NOT NULL");
    assert_eq!(now, [format!("{label} | Міст")]);
    assert_eq!(s.one(&format!("SELECT count(*) FROM applied_statements WHERE label_id='{label}' AND sign=1")), "2");
}

#[test]
fn a_named_face_stays_when_the_label_is_put_on_the_file_too() {
    let s = Space::new();
    let a = s.id(WAVES);
    let faces = |s: &Space| {
        s.rows("SELECT count(*) FROM user_faces")
    };
    s.write(move |con| people::name_faces(con, &[face(&a, 0), face(&a, 1)], "Ольга"));
    assert_eq!(faces(&s), ["2"]);
    let olha = s.mark("Ольга", &[WAVES], 1);
    assert_eq!(faces(&s), ["2"], "the label put on by hand took the named faces away");
    let gone = s.act("drop", json!({"files": [s.id(WAVES)], "label": olha}));
    s.act("undrop", json!({"file": s.id(WAVES), "label": olha, "was": gone["was"]}));
    assert_eq!(faces(&s), ["2"], "«Повернути» brings the label back without the faces");
}

#[test]
fn named_faces_go_with_the_label_into_the_one_it_is_merged_with() {
    // the merge from a label's page, and the merge of labels with one name from the search
    for by_search in [false, true] {
        let s = Space::new();
        let (a, b) = (s.id(WAVES), s.id(PIER));
        let (one, two) = s.write(move |con| {
            let one = people::name_faces(con, &[face(&a, 0), face(&b, 0)], "Оля")?;
            Ok((one, people::name_faces(con, &[face(&a, 1)], "Ольга")?))
        });
        if by_search {
            skrynia_app_core::slices::merge(&s.core, &[one, two], Some("Ольга")).unwrap();
        } else {
            s.act("merge", json!({"id": one, "into_id": two}));
        }
        let left = s.rows(
            "SELECT f.file_id,count(*) FROM user_faces f JOIN labels l ON l.id=f.label_id WHERE l.name='Ольга' GROUP BY 1",
        );
        let mut want = vec![format!("{} | 2", s.id(WAVES)), format!("{} | 1", s.id(PIER))];
        want.sort();
        assert_eq!(left, want, "by search: {by_search}");
    }
}

/// Throw away all the archive worked out: every row and column of its layer, and the labels it made of which nobody
/// said anything. What is left is the files, where they came from, and his words.
fn forget_the_archives_layer(con: &Connection) -> skrynia_store::Result<()> {
    con.execute_batch(
        "DELETE FROM results; DELETE FROM embeddings; DELETE FROM label_suggestions; DELETE FROM decision_proposals;
         DELETE FROM search; DELETE FROM tasks; DELETE FROM label_use; DELETE FROM label_guesses;
         DELETE FROM label_links WHERE source<>'user' AND legacy<>2;
         DELETE FROM meta WHERE key<>'schema_version';
         -- whose space a file was added to is written when it is added, like its origins
         DELETE FROM file_labels WHERE model<>'owner' AND (model<>'' OR provenance NOT IN ('user','merge'));
         UPDATE files SET extra='{}',taken_at=NULL,date_source=NULL,sensitive=0,width=NULL,height=NULL,
             pixel_hash=NULL,dhash=NULL,parse_state='pending',reader=NULL,reader_version=NULL,delete_candidate=0;
         -- what the archive says of a label: nothing. The roots of the facets are the program's own
         UPDATE labels SET properties=CASE WHEN json_extract(properties,'$.project_root') IS NULL THEN '{}'
             ELSE json_object('project_root',json_extract(properties,'$.project_root')) END WHERE role IS NOT NULL;
         -- the copies of his words are the database's own work: make them say something else
         UPDATE labels SET name='x '||id,name_key='x' WHERE id IN (SELECT label_id FROM user_label_facts WHERE what='name');",
    )?;
    loop {
        let n = con.execute(
            "DELETE FROM labels WHERE role NOT IN ('tag','entity','collection','smart','space')
             AND id NOT IN (SELECT label_id FROM user_labels UNION SELECT label_id FROM user_carried
                 UNION SELECT label_id FROM user_label_facts UNION SELECT label_id FROM label_aliases
                 UNION SELECT label_id FROM personal_label_names UNION SELECT from_id FROM label_links
                 UNION SELECT to_id FROM label_links UNION SELECT context_parent FROM labels)",
            [],
        )?;
        if n == 0 {
            return Ok(());
        }
    }
}

/// The rule itself (docs/layers.md, 1.5): the archive's layer is made again from nothing over what he said, and nothing
/// of his is lost. A new kind of data kept in the wrong place fails here.
#[test]
fn all_the_archive_worked_out_can_be_thrown_away() {
    let s = Space::new();
    s.archive_works();
    he_speaks(&s);
    // the rest of what he can say: of labels, his and the archive's, and answers to its questions
    let sea = s.one("SELECT id FROM labels WHERE name='Море' AND role='tag'");
    let papers = s.one("SELECT id FROM labels WHERE name='Папери' AND role='tag'");
    s.act("rename", json!({"id": papers, "name": "Документи"}));
    s.act("hide_label", json!({"id": papers}));
    s.act("label_flag", json!({"id": sea, "flag": "nsfw", "on": true}));
    s.act("kind", json!({"id": sea, "kind": "місце"}));
    s.act("label_pair", json!({"a": sea, "b": papers, "act": "distinct", "name": ""}));
    let project = s.one("SELECT id FROM label_details WHERE json_extract(extra,'$.project_root') IS NOT NULL");
    s.act("project", json!({"id": project, "yes": true}));
    s.act("rename", json!({"id": project, "name": "Міст"}));
    s.act("trash", json!({"files": [s.id(PIER)], "how": "button"}));
    s.act("restore", json!({"files": [s.id(PIER)]}));
    let (a, b) = (s.id(WAVES), s.id(DEAL));
    s.write(move |con| {
        use skrynia_store::{answers, said};
        said::change_facts(con, &a, |f| f.keep = Some(true))?;
        said::change_facts(con, &b, |f| f.chose = Some(json!({"чому": "ти обрав інший кадр", "лишено": a})))?;
        answers::add(con, answers::NOT_COPIES, &json!([a, b]))?;
        answers::add(con, answers::PAIRS, &json!([a, b, false]))?;
        let mut m = skrynia_import::dupmodel::Model::load(con)?;
        m.answer(&[(a, b, [0.1, 0.2, 0.0, 1.0, 0.0, 0.5])], 0.0);
        m.save(con)
    });
    s.archive_works();
    let (his, picture) = (s.his(), s.picture());
    assert!(his.len() > 24, "{his:#?}");
    for kind in ["mark", "faces", "fact", "label", "answer", "decision"] {
        assert!(his.iter().any(|h| h.starts_with(kind)), "nothing of {kind}");
    }

    s.write(|con| forget_the_archives_layer(con));
    assert_eq!(his, s.his(), "his words went with the archive's");
    // his words are in force with nothing worked out
    assert_eq!(s.date(WAVES), "2019-03-08T00:00:00 | user");
    assert_eq!(s.one("SELECT name FROM labels WHERE id IN (SELECT id FROM labels WHERE name='Документи')"), "Документи");
    assert_ne!(picture, s.picture(), "nothing was thrown away");

    s.archive_works();
    assert_eq!(his, s.his());
    let now = s.picture();
    let only = |x: &[String], y: &[String]| -> Vec<String> { x.iter().filter(|i| !y.contains(i)).cloned().collect() };
    assert!(picture == now, "only before: {:#?}\nonly after: {:#?}", only(&picture, &now), only(&now, &picture));
}

/// Sixty pictures of two things, thirty of each, as the model sees them; taken over many days.
fn pictures() -> (tempfile::TempDir, Core, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open_or_create(&dir.path().join("Архів")).unwrap();
    let ids: Vec<String> = (0..60).map(|n| format!("{:064x}", n + 1)).collect();
    let all = ids.clone();
    core.writer()
        .submit(Priority::User, move |con| {
            let model = skrynia_graphs::facts::clip_model_name();
            for (n, id) in all.iter().enumerate() {
                con.execute(
                    "INSERT INTO files(id,size,ext,kind,taken_at,date_source,parse_state,added_at,extra)
                     VALUES(?,?,'.jpg','image',?,'exif','ok','2026-01-01','{\"date_reliability\": 1.0}')",
                    rusqlite::params![id, 1000 + 37 * n, format!("2024-{:02}-{:02}T{:02}:00:00", 1 + n % 12, 1 + n % 28, 8 + n % 11)],
                )?;
                // the thing itself, and a little of what is different in every picture
                let mut v = [0f32; 34];
                v[n / 30] = 1.0;
                v[2 + n % 32] = 0.25;
                let len = v.iter().map(|x| x * x).sum::<f32>().sqrt();
                let blob: Vec<u8> = v.iter().flat_map(|x| (x / len).to_le_bytes()).collect();
                con.execute(
                    "INSERT INTO embeddings(file_id,model,dim,vec,created_at) VALUES(?,?,34,?,'2026-01-01')",
                    rusqlite::params![id, model, blob],
                )?;
            }
            Ok(())
        })
        .wait()
        .unwrap();
    (dir, core, ids)
}

/// What the archive would ask now: (label, file), from the suggestions and the check of missing labels.
fn asked(core: &Core) -> Vec<(String, String)> {
    skrynia_review::background::run(core.writer(), &AtomicBool::new(false)).unwrap();
    let con = core.reader().unwrap();
    let mut st = con
        .prepare(
            "SELECT label_id,file_id FROM label_suggestions WHERE sign>0
             UNION SELECT json_extract(c.value,'$.label'),f.value FROM meta m,json_each(m.value,'$.checks') c,json_each(c.value,'$.files') f
             WHERE m.key='label_checks' AND json_extract(c.value,'$.ask')='missing'",
        )
        .unwrap();
    let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    v
}

#[test]
fn proposals_are_built_on_his_labels_and_follow_a_later_answer() {
    let (_d, core, ids) = pictures();
    assert!(asked(&core).is_empty(), "with none of his labels there is nothing to build on");

    let mark = |files: &[String], name: &str, sign: i64| {
        pages::act(&core, "mark", &json!({"files": files, "name": name, "sign": sign})).unwrap()["label"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    // a label he puts on later is the base of the next proposals
    let bag = mark(&ids[..12], "Сумка", 1);
    let belt = mark(&ids[30..42], "Пояс", 1);
    let first = asked(&core);
    assert!(!first.is_empty());
    for (label, file) in &first {
        let n = ids.iter().position(|i| i == file).unwrap();
        assert_eq!(*label, if n < 30 { bag.clone() } else { belt.clone() }, "picture {n}");
        assert!(!(..12).contains(&n) && !(30..42).contains(&n), "asked about a picture he has labelled: {n}");
    }

    // he answers about two of them: neither is asked about again, however often the archive looks
    let of_bag: Vec<String> = first.iter().filter(|a| a.0 == bag).map(|a| a.1.clone()).collect();
    assert!(of_bag.len() >= 2, "{of_bag:?}");
    mark(&of_bag[..1], "Сумка", -1);
    mark(&of_bag[1..2], "Сумка", 1);
    for _ in 0..2 {
        let now = asked(&core);
        assert!(!now.iter().any(|(l, f)| *l == bag && of_bag[..2].contains(f)));
        let con = core.reader().unwrap();
        let said = |f: &String| -> i64 {
            con.query_row("SELECT yes FROM user_labels WHERE label_id=? AND file_id=?", [&bag, f], |r| r.get(0)).unwrap()
        };
        assert_eq!((said(&of_bag[0]), said(&of_bag[1])), (0, 1));
        let n: i64 = con.query_row("SELECT count(*) FROM user_labels", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 26, "only he writes his layer");
    }
}
