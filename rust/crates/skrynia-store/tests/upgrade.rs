mod common;

use rusqlite::{params, Connection};
use serde_json::json;
use skrynia_store::labels::{assign, label_id, Assign, Scope};
use skrynia_store::upgrade::{upgrade, Upgraded};
use skrynia_store::{answers, said, Archive, Error};

#[test]
fn schema_8_is_copied_then_upgraded_once() {
    let (dir, old) = common::old_archive(8);
    let made = |con: &Connection| -> skrynia_store::Result<_> {
            let f1 = common::add_file(con, 'a');
            let f2 = common::add_file(con, 'b');
            let label = |role: &str, name: &str, author: Option<i64>| -> rusqlite::Result<String> {
                let id = uuid::Uuid::new_v4().to_string();
                con.execute(
                    "INSERT INTO labels(id,name,name_key,author,level,service,sensitive,nsfw,created_at,updated_at,role)
                     VALUES(?1,?2,label_name_key(?2),?4,'own',0,0,0,'2026','2026',?3)",
                    params![id, name, role, author],
                )?;
                Ok(id)
            };
            let named = label("event", "Похід", None)?;
            let open = label("event", "Субота", None)?;
            let tag = label("tag", "Карпати", Some(1))?;
            let engine = Assign { model: "events-v1", ..Default::default() };
            for f in [&f1, &f2] {
                assign(con, f, &named, "model", &engine)?;
                assign(con, f, &open, "model", &engine)?;
            }
            con.execute("UPDATE labels SET properties=json_set(properties,'$.renamed',1) WHERE id=?", [&named])?;
            con.execute("UPDATE labels SET properties=json_set(properties,'$.aliases',json('[\"Karpaty\",\"  \"]')) WHERE id=?", [&tag])?;
            con.execute(
                "INSERT INTO journal(at,user_id,action,entity,entity_id) VALUES('2999-01-01',1,'rename','label',?)",
                [&named],
            )?;
            con.execute(
                "INSERT INTO search(file_id,name,path,body,labels) VALUES(?,'a.jpg','/a.jpg','','old')",
                [&f1],
            )?;
            Ok((named, open, tag, f1, f2))
        };
    let (named, open, tag, f1, f2) = made(&old).unwrap();
    old.execute_batch("COMMIT").unwrap();
    let path = common::db_path(&dir);
    drop(old);
    assert!(matches!(
        Archive::open(&path),
        Err(Error::SchemaVersion {
            found: 8,
            expected: 11
        })
    ));

    let done = upgrade(&path).unwrap();
    assert_eq!(done.from, 8);
    let backup = done.backup.expect("a copy before the upgrade");
    let copy = Connection::open(&backup).unwrap();
    let v: String = copy
        .query_row(
            "SELECT value FROM meta WHERE key='schema_version'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(v, "8", "the copy is the archive as it was");

    let archive = Archive::open(&path).unwrap();
    let con = archive.connection();
    let sources = |lid: &str| -> Vec<String> {
        let mut st = con
            .prepare("SELECT source||' '||model FROM file_labels WHERE label_id=? ORDER BY file_id")
            .unwrap();
        st.query_map([lid], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    // the event the user named keeps its members; the other stays a proposal for «Знахідки»
    assert_eq!(sources(&named), ["derived retained-event:events-v1"; 2]);
    assert_eq!(sources(&open), ["proposal events-v1"; 2]);
    let candidates: i64 = con
        .query_row(
            "SELECT COUNT(*) FROM finding_candidates WHERE label_id=?",
            [&open],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(candidates, 2);
    let applied: i64 = con
        .query_row(
            "SELECT COUNT(*) FROM applied_statements WHERE label_id IN (?,?)",
            params![named, open],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(applied, 2);
    let alias: (String, String) = con
        .query_row(
            "SELECT alias,folded FROM label_aliases WHERE label_id=?",
            [&tag],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(alias, ("Karpaty".into(), "karpaty".into()));
    let labels: String = con
        .query_row("SELECT labels FROM search WHERE file_id=?", [&f1], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(
        labels.contains("Похід") && !labels.contains("Субота"),
        "{labels}"
    );
    let _ = f2;
    drop(archive);

    // already current: nothing copied, nothing changed
    assert_eq!(
        upgrade(&path).unwrap(),
        Upgraded {
            from: 11,
            backup: None
        }
    );
}

#[test]
fn other_versions_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");
    Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT); INSERT INTO meta VALUES('schema_version','7');")
        .unwrap();
    assert!(matches!(
        upgrade(&path),
        Err(Error::SchemaVersion {
            found: 7,
            expected: 11
        })
    ));
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "no copy for a refused archive"
    );
}

/// The user, 2026-12-14: «мітки ті, що ставить користувач, вони записуються просто як 100% так чи 100%
/// ні, просто в окремому місці». His statements move into their own store one for one; the archive's
/// layer stays as it was; nothing is lost; afterwards nothing but his store can change them.
#[test]
fn schema_9_keeps_every_label_of_his_in_his_own_store() {
    let (dir, was) = common::old_archive(9);
    let made = |con: &Connection| -> skrynia_store::Result<_> {
            let f: Vec<String> = ['a', 'b', 'c'].iter().map(|c| common::add_file(con, *c)).collect();
            let sea = label_id(con, "tag", "Море", None, None, Some(1), Scope::Own)?;
            let cat = label_id(con, "tag", "Кіт", None, None, Some(1), Scope::Own)?;
            let old = label_id(con, "tag", "Старе", None, None, Some(1), Scope::Own)?;
            Ok((sea, cat, old, f))
        };
    let (sea, cat, old, f) = made(&was).unwrap();
    // rows as schema 9 holds them: his yes, his «точно ні», a confirmed one, a historical one and the
    // archive's own guess beside his
    {
        let con = &was;
        let row = |fid: &str, lid: &str, prov: &str, model: &str, src: &str, value: f64, attr: &str| {
            con.execute(
                "INSERT INTO file_labels(file_id,label_id,user_id,source,model,provenance,value,confidence,
                 confirmations,created_at,updated_at,attribution,solid) VALUES(?,?,?,?,?,?,?,.8,1,'2026','2026',?,?)",
                params![fid, lid, (prov == "user").then_some(1), src, model, prov, value, attr, prov == "user"],
            )
            .unwrap();
        };
        row(&f[0], &sea, "user", "", "set", 0.8, "user");
        row(&f[1], &sea, "user", "", "confirmed", 0.8, "user");
        row(&f[2], &sea, "user", "", "set", -0.8, "user");
        row(&f[0], &old, "user", "", "set", 0.5, "historical");
        row(&f[1], &cat, "model", "clip", "derived", 0.6, "archive");
        row(&f[0], &cat, "model", "clip", "derived", 0.6, "archive");
    }
    let before: Vec<(String, String, String, f64, String)> = all_rows(&was);
    was.execute_batch("COMMIT").unwrap();
    let path = common::db_path(&dir);
    drop(was);
    let done = upgrade(&path).unwrap();
    assert_eq!(done.from, 9);
    assert!(done.backup.is_some(), "a copy first");

    let mut archive = Archive::open(&path).unwrap();
    assert_eq!(all_rows(archive.connection()), before, "the rows of the archive are as they were");
    let his = |con: &Connection| -> Vec<(String, String, i64, String)> {
        let mut st = con
            .prepare("SELECT file_id,label_id,yes,how FROM user_labels ORDER BY file_id,label_id")
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect()
    };
    assert_eq!(
        his(archive.connection()),
        vec![
            (f[0].clone(), sea.clone(), 1, "set".into()),
            (f[1].clone(), sea.clone(), 1, "confirmed".into()),
            (f[2].clone(), sea.clone(), 0, "set".into()),
        ],
        "his three statements, the historical one and the archive's left out"
    );

    // the archive cannot write or turn a statement of his
    let con = archive.connection();
    assert!(con
        .execute("UPDATE file_labels SET value=-0.5 WHERE file_id=? AND label_id=? AND provenance='user'", params![f[0], sea])
        .is_err());
    assert!(con
        .execute("UPDATE file_labels SET attribution='archive' WHERE file_id=? AND label_id=? AND provenance='user'", params![f[1], sea])
        .is_err());
    assert!(con
        .execute(
            "INSERT INTO file_labels(file_id,label_id,user_id,source,model,provenance,value,confidence,
             confirmations,created_at,updated_at,attribution,solid) VALUES(?,?,1,'set','','user',.9,.9,1,'x','x','user',1)",
            params![f[2], cat],
        )
        .is_err());
    // the archive's own confidence about his label it may keep
    con.execute("UPDATE file_labels SET confidence=.42 WHERE file_id=? AND label_id=? AND provenance='user'", params![f[0], sea])
        .unwrap();

    // his own acts go through his store: a new «так», a changed mind, a label taken back
    archive
        .write(|con| {
            let user = Assign { sign: 1, confidence: 0.7, statement_source: Some("set"), attribution: Some("user"), ..Default::default() };
            assign(con, &f[2], &cat, "user", &user)?;
            assign(con, &f[2], &sea, "user", &user)?;
            con.execute("DELETE FROM file_labels WHERE file_id=? AND label_id=? AND provenance='user'", params![f[1], sea])?;
            Ok(())
        })
        .unwrap();
    let now = his(archive.connection());
    assert!(now.contains(&(f[2].clone(), cat.clone(), 1, "set".into())));
    assert!(now.contains(&(f[2].clone(), sea.clone(), 1, "set".into())));
    assert!(!now.iter().any(|r| r.0 == f[1] && r.1 == sea), "taken back: gone from his store too");
    let copies: i64 = archive
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM trusted_label_statements t JOIN user_labels u USING(file_id,label_id)
             WHERE (t.value>0)=(u.yes=1)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(copies as usize, now.len(), "every statement of his has its copy for the pages");
}

fn all_rows(con: &Connection) -> Vec<(String, String, String, f64, String)> {
    let mut st = con
        .prepare("SELECT file_id,label_id,provenance||' '||model||' '||source,value,attribution FROM file_labels ORDER BY rowid")
        .unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

/// Step 11: each of his words is where it belongs, and the pages have what they had.
#[test]
fn schema_10_puts_each_word_of_his_apart() {
    let (dir, con) = common::old_archive(10);
    let f: Vec<String> = "abcdefg".chars().map(|c| common::add_file(&con, c)).collect();
    let label = |id: &str, role: &str, name: &str, props: &str| {
        con.execute(
            "INSERT INTO labels(id,name,name_key,author,level,service,sensitive,nsfw,properties,created_at,updated_at,role)
             VALUES(?1,?2,label_name_key(?2),1,'own',0,coalesce(json_extract(?4,'$.sensitive'),0)<>0,
             coalesce(json_extract(?4,'$.nsfw'),0)<>0,?4,'2026','2026',?3)",
            params![id, name, role, props],
        )
        .unwrap();
        id.to_owned()
    };
    let sea = label("00000000-0000-0000-0000-000000000001", "tag", "Море", r#"{"kind":"місце","hidden":1}"#);
    let mama = label("00000000-0000-0000-0000-000000000002", "tag", "Мама", r#"{"kind":"людина","made_by":"user"}"#);
    let trip = label("00000000-0000-0000-0000-000000000003", "event", "Похід", r#"{"renamed":true,"start":"2024-05-01"}"#);
    let auto = label("00000000-0000-0000-0000-000000000004", "event", "10:00–11:00", r#"{"size":3}"#);
    let project = label("00000000-0000-0000-0000-000000000005", "collection", "Робота", r#"{"kind":"проєкт","project_root":"Робота","sure":true}"#);
    con.execute_batch(&format!(
        r#"UPDATE files SET taken_at='2020-02-03T00:00:00',date_source='user',sensitive=1,
             extra='{{"date_user":"2020-02-03T00:00:00","date_exif":"2024-05-01T10:00:00","sensitive_user":true,"flags":[]}}' WHERE id='{0}';
           UPDATE files SET extra='{{"sensitive_user":false,"keep":true}}' WHERE id='{1}';
           UPDATE files SET trashed_at='2026-12-01T10:00:00+02:00',extra='{{"dedupe":{{"чому":"ти обрав інший кадр"}},"trash_from":{{"1":"Фото/в.jpg"}}}}' WHERE id='{2}';
           UPDATE files SET trashed_at='2026-12-02T10:00:00+02:00',extra='{{"gone":"2026-12-02T10:00:00+02:00","became":"{0}"}}' WHERE id='{3}';
           UPDATE files SET trashed_at='2026-11-01T10:00:00+02:00',extra='{{"gone":"2026-12-02T10:00:00+02:00"}}' WHERE id='{4}';
           INSERT INTO user_labels VALUES('{0}','{sea}',1,1,'set','2026-12-01'),('{0}','{mama}',1,1,'set','2026-12-01'),('{1}','{sea}',1,0,'set','2026-12-01');
           UPDATE file_labels SET properties='{{"story":"s1"}}' WHERE file_id='{0}' AND label_id='{sea}';
           UPDATE file_labels SET confidence=.42,properties='{{"faces":[{{"file":"{0}","index":0,"box":[1.0,2.0,3.0,4.0]}},{{"file":"{0}","index":1,"box":[9.0,2.0,3.0,4.0]}}]}}'
             WHERE file_id='{0}' AND label_id='{mama}';
           INSERT INTO file_labels(file_id,label_id,user_id,source,model,provenance,value,confidence,confirmations,created_at,updated_at,attribution,solid)
             VALUES('{5}','{sea}',1,'set','','user',.8,.8,1,'2026','2026','archive',1),
                   ('{6}','{sea}',1,'set','','user',.7,.7,1,'2026','2026','historical',1),
                   ('{5}','{auto}',NULL,'proposal','events-v1','model',.6,.6,1,'2026','2026','archive',0);
           INSERT INTO meta VALUES('labels_distinct','[[3,4]]'),('labels_distinct_uuid','[["{mama}","{sea}"]]'),
             ('pair_answers','[["{1}","{0}",true],["{0}","{2}",false]]'),('not_projects','["Архів"]'),
             ('face_decisions','{{"not":[{{"face":{{"file":"{1}","index":0,"box":[1.0,2.0,3.0,4.0]}},"label":"{mama}"}}],"apart":[]}}'),
             ('named_series:k1','Осінь'),('dismissed_finding:k2','2026-12-01 10:00:00'),('label_checks_answers','{{"merge":[1,2]}}'),
             ('fusion_events','[]'),('bin_days','30');"#,
        f[0], f[1], f[2], f[3], f[4], f[5], f[6]
    ))
    .unwrap();
    let shown = |con: &Connection| -> Vec<String> {
        let mut out = Vec::new();
        for sql in [
            "SELECT id||' '||coalesce(taken_at,'')||' '||coalesce(date_source,'')||' '||sensitive FROM files ORDER BY id",
            "SELECT id||' '||name||' '||name_key||' '||type||' '||sensitive||nsfw FROM label_details JOIN
                 (SELECT id AS i,name_key,sensitive,nsfw FROM labels) ON i=id ORDER BY id",
            "SELECT file_id||' '||label_id||' '||sign||' '||confidence FROM applied_statements ORDER BY file_id,label_id",
        ] {
            let mut st = con.prepare(sql).unwrap();
            out.extend(st.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()));
        }
        out
    };
    let before = shown(&con);
    con.execute_batch("COMMIT").unwrap();
    drop(con);
    let path = common::db_path(&dir);
    let done = upgrade(&path).unwrap();
    assert_eq!(done.from, 10);
    let copy = Connection::open(done.backup.unwrap()).unwrap();
    assert_eq!(skrynia_store::schema_version(&copy).unwrap(), 10, "the copy is the archive as it was");

    let mut archive = Archive::open(&path).unwrap();
    let con = archive.connection();
    assert_eq!(shown(con), before, "he sees what he saw");
    let list = |sql: &str| -> Vec<String> {
        let mut st = con.prepare(sql).unwrap();
        st.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    let a = |i: usize| f[i].chars().next().unwrap();
    // the facts of files, and what was read from them left without them
    let x = said::facts(con, &f[0]).unwrap();
    assert_eq!((x.date.as_deref(), x.sensitive), (Some("2020-02-03T00:00:00"), Some(true)));
    let y = said::facts(con, &f[1]).unwrap();
    assert_eq!((y.date, y.sensitive, y.keep), (None, Some(false), Some(true)));
    assert_eq!(said::facts(con, &f[2]).unwrap().chose, Some(json!({"чому": "ти обрав інший кадр"})));
    assert_eq!(list("SELECT extra FROM files WHERE extra<>'{}' ORDER BY id"), [r#"{"date_exif":"2024-05-01T10:00:00","flags":[]}"#]);
    // the bin, a file that is missing, and one erased from the bin: told apart now
    assert_eq!(
        list(
            "SELECT substr(id,1,1)||' '||coalesce(trashed_at,'-')||' '||coalesce(gone_at,'-')||' '||here FROM files
             WHERE NOT here ORDER BY id"
        ),
        [
            format!("{} 2026-12-01T10:00:00+02:00 - 0", a(2)),
            format!("{} - 2026-12-02T10:00:00+02:00 0", a(3)),
            format!("{} 2026-11-01T10:00:00+02:00 2026-12-02T10:00:00+02:00 0", a(4)),
        ]
    );
    assert_eq!(list("SELECT trash_from FROM files WHERE trash_from IS NOT NULL"), [r#"{"1":"Фото/в.jpg"}"#]);
    assert_eq!(list("SELECT became FROM files WHERE became IS NOT NULL"), [f[0].clone()]);
    // statements, faces, what was carried
    assert_eq!(list("SELECT said FROM user_labels WHERE said IS NOT NULL"), [r#"{"story":"s1"}"#]);
    assert_eq!(said::faces(con, &f[0], &mama).unwrap().len(), 2);
    assert_eq!(said::faces(con, &f[0], &mama).unwrap()[1]["index"], 1);
    assert_eq!(list("SELECT substr(file_id,1,1)||' '||who FROM user_carried ORDER BY file_id"), [format!("{} archive", a(5)), format!("{} historical", a(6))]);
    assert_eq!(list("SELECT provenance||' '||source||' '||solid FROM file_labels WHERE attribution='archive' AND model=''"), ["merge derived 0"]);
    // labels
    let facts = |l: &str| said::label_facts(con, l).unwrap();
    assert_eq!(json!(facts(&sea)), json!({"hidden": 1, "kind": "місце"}));
    assert_eq!(json!(facts(&trip)), json!({"name": "Похід"}));
    assert_eq!(json!(facts(&project)), json!({"sure": true}), "the kind of a project is the archive's word");
    assert!(facts(&auto).is_empty());
    // answers
    assert_eq!(answers::value(con, answers::DISTINCT).unwrap(), json!([[sea, mama]]));
    assert_eq!(answers::value(con, answers::PAIRS).unwrap(), json!([[f[0], f[1], true], [f[0], f[2], false]]));
    assert_eq!(answers::value(con, answers::NOT_PROJECTS).unwrap(), json!(["Архів"]));
    assert_eq!(answers::value(con, answers::FACES).unwrap()["not"][0]["label"], json!(mama));
    assert_eq!(answers::get(con, answers::NAMED_SERIES, "k1").unwrap(), Some(json!("Осінь")));
    assert_eq!(answers::get(con, answers::NOT_FINDING, "k2").unwrap(), Some(json!("2026-12-01 10:00:00")));
    assert_eq!(answers::value(con, answers::LABEL_COUNTS).unwrap(), json!({"merge": [1, 2]}));
    assert_eq!(list("SELECT key FROM meta ORDER BY key"), ["bin_days", "fusion_events", "schema_version"]);

    // the archive writes over his words: they stand, and its own is kept beside them
    archive
        .write(|con| {
            con.execute("UPDATE files SET taken_at='2024-05-01',date_source='exif',sensitive=0,extra='{}' WHERE id=?", [&f[0]])?;
            con.execute("UPDATE label_details SET name='11:00–12:00',extra='{\"size\":5}' WHERE id=?", [&trip])?;
            con.execute("UPDATE label_details SET extra='{}' WHERE id=?", [&sea])?;
            Ok(())
        })
        .unwrap();
    let con = archive.connection();
    assert_eq!(shown(con), before);
    let props = |id: &str| -> serde_json::Value {
        let t: String = con.query_row("SELECT properties FROM labels WHERE id=?", [id], |r| r.get(0)).unwrap();
        serde_json::from_str(&t).unwrap()
    };
    assert_eq!(props(&trip), json!({"size": 5, "renamed": true}));
    assert_eq!(props(&sea), json!({"hidden": 1, "kind": "місце"}));
}

/// His name of a label the archive made is taken away: the archive's own, as it calls the label by then, is there.
#[test]
fn the_archives_own_name_waits_under_his() {
    let (_dir, mut archive) = common::new_archive();
    archive
        .write(|con| {
            let l = label_id(con, "event", "10:00–11:00", None, None, None, Scope::Own)?;
            let see = |con: &Connection| -> (String, Option<i64>) {
                con.query_row("SELECT name,json_extract(extra,'$.renamed') FROM label_details WHERE id=?", [&l], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .unwrap()
            };
            said::name_label(con, &l, "Похід")?;
            said::say_label(con, &l, "nsfw", Some(&json!(1)))?;
            assert_eq!(see(con), ("Похід".into(), Some(1)));
            con.execute("UPDATE label_details SET name='10:00–12:00' WHERE id=?", [&l])?;
            assert_eq!(see(con), ("Похід".into(), Some(1)));
            said::name_label(con, &l, "Карпати")?;
            assert_eq!(see(con), ("Карпати".into(), Some(1)));
            let flag = |con: &Connection| -> i64 { con.query_row("SELECT nsfw FROM labels WHERE id=?", [&l], |r| r.get(0)).unwrap() };
            assert_eq!(flag(con), 1);
            said::say_label(con, &l, "name", None)?;
            said::say_label(con, &l, "nsfw", None)?;
            assert_eq!(see(con), ("10:00–12:00".into(), None));
            assert_eq!(flag(con), 0);
            Ok(())
        })
        .unwrap();
}
