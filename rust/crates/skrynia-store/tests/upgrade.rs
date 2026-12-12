mod common;

use rusqlite::{params, Connection};
use skrynia_store::labels::{assign, label_id, Assign, Scope};
use skrynia_store::upgrade::{upgrade, Upgraded};
use skrynia_store::{Archive, Error};

/// Turn a new archive back into schema 8: schema 9 only adds these objects.
fn as_schema_8(con: &Connection) {
    con.execute_batch(
        "DROP VIEW applied_statements; DROP VIEW applied_file_labels; DROP VIEW event_candidates;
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
            expected: 9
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
            from: 9,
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
            expected: 9
        })
    ));
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "no copy for a refused archive"
    );
}
