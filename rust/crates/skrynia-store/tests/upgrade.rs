mod common;

use rusqlite::{params, Connection};
use skrynia_store::labels::{assign, label_id, Assign, Scope};
use skrynia_store::upgrade::{upgrade, Upgraded};
use skrynia_store::{Archive, Error};

/// Turn a new archive back into schema 8: schemas 9 and 10 only add these objects.
fn as_schema_8(con: &Connection) {
    con.execute_batch(
        "DROP TRIGGER user_labels_guard_insert; DROP TRIGGER user_labels_guard_update;
         DROP TRIGGER user_labels_copy_gone; DROP TABLE user_labels;
         DROP VIEW applied_statements; DROP VIEW applied_file_labels; DROP VIEW event_candidates;
         DROP VIEW finding_candidates; DROP TABLE previously_adopted_events; DROP TABLE label_aliases;
         UPDATE meta SET value='8' WHERE key='schema_version';",
    )
    .unwrap();
}

#[test]
fn schema_8_is_copied_then_upgraded_once() {
    let (dir, mut archive) = common::new_archive();
    let (named, open, tag, f1, f2) = archive
        .write(|con| {
            let f1 = common::add_file(con, 'a');
            let f2 = common::add_file(con, 'b');
            let named = label_id(con, "event", "Похід", None, None, None, Scope::Own)?;
            let open = label_id(con, "event", "Субота", None, None, None, Scope::Own)?;
            let tag = label_id(con, "tag", "Карпати", None, None, Some(1), Scope::Own)?;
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
        })
        .unwrap();
    as_schema_8(archive.connection());
    let path = common::db_path(&dir);
    drop(archive);
    assert!(matches!(
        Archive::open(&path),
        Err(Error::SchemaVersion {
            found: 8,
            expected: 10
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
            from: 10,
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
            expected: 10
        })
    ));
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "no copy for a refused archive"
    );
}

/// Turn a new archive back into schema 9: schema 10 only adds the user's own store.
fn as_schema_9(con: &Connection) {
    con.execute_batch(
        "DROP TRIGGER user_labels_guard_insert; DROP TRIGGER user_labels_guard_update;
         DROP TRIGGER user_labels_copy_gone; DROP TABLE user_labels;
         UPDATE meta SET value='9' WHERE key='schema_version';",
    )
    .unwrap();
}

/// The user, 2026-12-14: «мітки ті, що ставить користувач, вони записуються просто як 100% так чи 100%
/// ні, просто в окремому місці». His statements move into their own store one for one; the archive's
/// layer stays as it was; nothing is lost; afterwards nothing but his store can change them.
#[test]
fn schema_9_keeps_every_label_of_his_in_his_own_store() {
    let (dir, mut archive) = common::new_archive();
    let (sea, cat, old, f) = archive
        .write(|con| {
            let f: Vec<String> = ['a', 'b', 'c'].iter().map(|c| common::add_file(con, *c)).collect();
            let sea = label_id(con, "tag", "Море", None, None, Some(1), Scope::Own)?;
            let cat = label_id(con, "tag", "Кіт", None, None, Some(1), Scope::Own)?;
            let old = label_id(con, "tag", "Старе", None, None, Some(1), Scope::Own)?;
            Ok((sea, cat, old, f))
        })
        .unwrap();
    as_schema_9(archive.connection());
    // rows as schema 9 holds them: his yes, his «точно ні», a confirmed one, a historical one and the
    // archive's own guess beside his
    {
        let con = archive.connection();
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
    let before: Vec<(String, String, String, f64, String)> = all_rows(archive.connection());
    let path = common::db_path(&dir);
    drop(archive);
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
