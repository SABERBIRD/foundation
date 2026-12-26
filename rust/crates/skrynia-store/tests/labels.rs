//! Labels and memberships, ported from the Python tests and the rules of `db.assign`.

mod common;

use common::{add_file, new_archive};
use rusqlite::{params, Connection};
use serde_json::{json, Map, Value};
use skrynia_store::journal::{log, resolve_legacy};
use skrynia_store::labels::{
    assign, clear_uncertain, facet, label_id, mark_uncertain, search, set_personal_name, unassign,
    Assign, Scope,
};
use skrynia_store::queue::{enqueue, get_result, save_result, ResultMeta};
use skrynia_store::{Archive, Error, SCHEMA_VERSION};

fn obj(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn ids(hits: Vec<skrynia_store::labels::LabelHit>) -> Vec<String> {
    hits.into_iter().map(|h| h.id).collect()
}

#[test]
fn a_new_archive_has_the_schema_and_the_tree() {
    let (dir, archive) = new_archive();
    let con = archive.connection();
    let version: String = con
        .query_row(
            "SELECT value FROM meta WHERE key='schema_version'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION.to_string());
    let slices: i64 = con
        .query_row("SELECT COUNT(*) FROM label_slices", [], |r| r.get(0))
        .unwrap();
    assert_eq!(slices, 23);
    let service: String = con
        .query_row(
            "SELECT name FROM labels WHERE service=1 AND role IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(service, "Метадані");
    let space: String = con
        .query_row("SELECT name FROM labels WHERE role='space'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(space, "особисте:1");
    drop(archive);
    Archive::open(common::db_path(&dir)).unwrap();
}

#[test]
fn another_schema_version_is_refused_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.sqlite");
    {
        let con = Connection::open(&path).unwrap();
        con.execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT); INSERT INTO meta VALUES('schema_version','7');")
            .unwrap();
    }
    match Archive::open(&path) {
        Err(Error::SchemaVersion {
            found: 7,
            expected: 11,
        }) => {}
        other => panic!("expected a schema version error, got {:?}", other.err()),
    }
    let con = Connection::open(&path).unwrap();
    let tables: i64 = con
        .query_row("SELECT COUNT(*) FROM sqlite_master", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tables, 2, "the old archive was changed");
    assert!(matches!(Archive::create(&path), Err(Error::NotEmpty(_))));
}

#[test]
fn writes_outside_a_transaction_are_refused() {
    let (_dir, archive) = new_archive();
    let err = label_id(
        archive.connection(),
        "tag",
        "Сумки",
        None,
        None,
        Some(1),
        Scope::Own,
    )
    .unwrap_err();
    assert!(matches!(err, Error::NotInTransaction));
}

/// Python: test_label_migration.test_shared_uuid_has_independent_names_and_private_labels_have_independent_ids
#[test]
fn shared_uuid_has_independent_names_and_private_labels_have_independent_ids() {
    let (_dir, mut archive) = new_archive();
    archive
        .write(|con| {
            con.execute(
                "INSERT INTO users VALUES(2,NULL,'друг','admin','2020-01-01')",
                [],
            )?;
            let shared = label_id(con, "tag", "Album", None, None, Some(1), Scope::Shared)?;
            assert_eq!(
                shared,
                label_id(con, "tag", "Album", None, None, Some(2), Scope::Shared)?
            );
            set_personal_name(con, &shared, 1, "Колекція")?;
            assert_eq!(search(con, "Колекція", 1, 20)?[0].id, shared);
            assert!(search(con, "Колекція", 2, 20)?.is_empty());
            assert_eq!(search(con, "Album", 2, 20)?[0].id, shared);
            let private: Vec<String> = (1..=2)
                .map(|u| label_id(con, "tag", "Особисте фото", None, None, Some(u), Scope::Own))
                .collect::<Result<_, _>>()?;
            assert_ne!(private[0], private[1]);
            for (user, ident) in (1..).zip(&private) {
                assert_eq!(
                    ids(search(con, "Особисте фото", user, 20)?),
                    vec![ident.clone()]
                );
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn search_folds_spelling_and_forgives_one_typo() {
    let (_dir, mut archive) = new_archive();
    archive
        .write(|con| {
            let shrike = label_id(con, "tag", "Шрайк", None, None, Some(1), Scope::Own)?;
            let red = label_id(
                con,
                "tag",
                "Шрайк червоний",
                None,
                None,
                Some(1),
                Scope::Own,
            )?;
            // The colour variant is its own label, never the same record as the model.
            assert_ne!(shrike, red);
            assert_eq!(
                ids(search(con, "Shrike", 1, 20)?),
                vec![shrike.clone(), red.clone()]
            );
            assert_eq!(search(con, "Shrajk", 1, 20)?[0].id, shrike);
            assert!(
                search(con, "Метадані", 1, 20)?.is_empty(),
                "service labels are not offered"
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn the_archive_never_overwrites_the_users_statement() {
    let (_dir, mut archive) = new_archive();
    archive
        .write(|con| {
            let photo = add_file(con, 'a');
            let shrike = label_id(con, "tag", "Шрайк", None, None, Some(1), Scope::Own)?;
            assign(
                con,
                &photo,
                &shrike,
                "user",
                &Assign {
                    sign: -1,
                    confidence: 0.9,
                    ..Default::default()
                },
            )?;
            // A model guess with the same source name would be a different row; a later user-less assign of
            // the same source and model must not touch the solid statement.
            con.execute(
                "UPDATE file_labels SET provenance='model', user_id=NULL WHERE label_id=?",
                [&shrike],
            )?;
            assign(
                con,
                &photo,
                &shrike,
                "model",
                &Assign {
                    confidence: 0.8,
                    ..Default::default()
                },
            )?;
            let (value, solid): (f64, bool) = con.query_row(
                "SELECT value,solid FROM file_labels WHERE label_id=?",
                [&shrike],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!((value, solid), (-0.9, true));
            unassign(con, &photo, &shrike, "model", "")?;
            let left: i64 = con.query_row(
                "SELECT COUNT(*) FROM file_labels WHERE label_id=?",
                [&shrike],
                |r| r.get(0),
            )?;
            assert_eq!(left, 1, "a solid statement cannot be taken off");
            Ok(())
        })
        .unwrap();
}

#[test]
fn assign_records_source_vote_and_confirmations_like_python() {
    let (_dir, mut archive) = new_archive();
    archive
        .write(|con| {
            let photo = add_file(con, 'a');
            let bag = label_id(con, "tag", "Сумки", None, None, Some(1), Scope::Own)?;
            let row = |model: &str| -> rusqlite::Result<(String, f64, i64, Option<i64>, String)> {
                con.query_row(
                    "SELECT source,value,confirmations,user_id,attribution FROM file_labels WHERE label_id=? AND model=?",
                    params![bag, model],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
            };
            assign(con, &photo, &bag, "user", &Assign { attribution: Some("user"), ..Default::default() })?;
            assert_eq!(row("")?, ("set".into(), 0.99, 1, Some(1), "user".into()));
            assign(con, &photo, &bag, "user", &Assign { statement_source: Some("confirmed"), confirm: true, ..Default::default() })?;
            assert_eq!(row("")?, ("confirmed".into(), 0.99, 2, Some(1), "user".into()));
            assign(con, &photo, &bag, "model", &Assign { model: "suggest", confidence: 0.0, ..Default::default() })?;
            let (source, value, ..) = row("suggest")?;
            assert_eq!(source, "proposal");
            assert!(value > 0.0 && value < 1e-300, "the vote stays strictly positive");
            let year = facet(con, "Рік", "2024")?;
            assign(con, &photo, &year, "signal", &Assign::default())?;
            let source: String = con.query_row("SELECT source FROM file_labels WHERE label_id=?", [&year], |r| r.get(0))?;
            assert_eq!(source, "service");
            Ok(())
        })
        .unwrap();
}

#[test]
fn uncertain_mark_carries_its_reason_and_can_be_cleared() {
    let (_dir, mut archive) = new_archive();
    archive
        .write(|con| {
            let photo = add_file(con, 'a');
            let bag = label_id(con, "tag", "Сумки", None, None, Some(1), Scope::Own)?;
            mark_uncertain(con, &photo, "events", "дата сумнівна", 0.4, Some(&bag))?;
            let value: String = con.query_row(
                "SELECT fl.properties FROM file_labels fl JOIN labels l ON l.id=fl.label_id WHERE l.name='Невпевнено'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(serde_json::from_str::<Value>(&value)?, json!({"чому": "дата сумнівна", "мітка": bag}));
            clear_uncertain(con, &photo, "events")?;
            let left: i64 = con.query_row(
                "SELECT COUNT(*) FROM file_labels fl JOIN labels l ON l.id=fl.label_id WHERE l.name='Невпевнено'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(left, 0);
            Ok(())
        })
        .unwrap();
}

#[test]
fn kind_and_part_of_become_links_through_the_shared_triggers() {
    let (_dir, mut archive) = new_archive();
    archive
        .write(|con| {
            let bags = label_id(con, "tag", "Сумки", None, None, Some(1), Scope::Own)?;
            let extra = obj(json!({"kind": "виріб", "part_of": bags, "sensitive": true}));
            let shrike = label_id(con, "tag", "Шрайк", None, Some(&extra), Some(1), Scope::Own)?;
            let (props, sensitive): (String, bool) =
                con.query_row("SELECT properties,sensitive FROM labels WHERE id=?", [&shrike], |r| Ok((r.get(0)?, r.get(1)?)))?;
            assert_eq!(props, r#"{"kind":"виріб","sensitive":true}"#);
            assert!(sensitive);
            let part: String =
                con.query_row("SELECT to_id FROM label_links WHERE from_id=? AND legacy=2", [&shrike], |r| r.get(0))?;
            assert_eq!(part, bags);
            // legacy_slice runs inside the trigger: the kind «виріб» places the label under «Вироби».
            let branch: String = con.query_row(
                "SELECT s.name FROM label_links k JOIN label_slices s ON s.label_id=k.to_id WHERE k.from_id=? AND k.legacy=1",
                [&shrike],
                |r| r.get(0),
            )?;
            assert_eq!(branch, "Вироби");
            Ok(())
        })
        .unwrap();
}

#[test]
fn journal_keeps_old_and_new_label_references() {
    let (_dir, mut archive) = new_archive();
    archive
        .write(|con| {
            let bag = label_id(con, "tag", "Сумки", None, None, Some(1), Scope::Own)?;
            let first = resolve_legacy(
                con,
                &[
                    json!(42),
                    json!("42"),
                    json!(bag),
                    json!(bag),
                    json!(-1),
                    json!(true),
                    json!("x"),
                ],
            )?;
            assert_eq!(first.len(), 2);
            assert_eq!(first[1], bag);
            assert_eq!(
                resolve_legacy(con, &[json!(42)])?,
                vec![first[0].clone()],
                "an old id keeps its UUID"
            );
            log(
                con,
                "part-of",
                "label",
                &json!(bag),
                Some(&obj(json!({"ціле": 42}))),
                None,
                Some(1),
            )?;
            let (entity_id, data, refs): (String, String, String) =
                con.query_row("SELECT entity_id,data,label_refs FROM journal", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?;
            assert_eq!(entity_id, bag);
            assert_eq!(data, r#"{"ціле":42}"#);
            assert_eq!(
                serde_json::from_str::<Vec<String>>(&refs)?,
                vec![bag.clone(), first[0].clone()]
            );
            Ok(())
        })
        .unwrap();
}

#[test]
fn queue_and_results() {
    let (_dir, mut archive) = new_archive();
    archive
        .write(|con| {
            let photo = add_file(con, 'a');
            let bag = label_id(con, "tag", "Сумки", None, None, Some(1), Scope::Own)?;
            enqueue(con, "recheck", "", Some(&bag), 50)?;
            con.execute("UPDATE tasks SET state='done'", [])?;
            enqueue(con, "recheck", "", Some(&bag), 20)?;
            enqueue(con, "recheck", "", Some(&bag), 70)?;
            enqueue(con, "parse", &photo, None, 50)?;
            let (state, priority): (String, i64) = con.query_row(
                "SELECT state,priority FROM tasks WHERE kind='recheck'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!((state.as_str(), priority), ("queued", 20));
            let label: i64 =
                con.query_row("SELECT label_id FROM tasks WHERE kind='parse'", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(label, 0);
            save_result(
                con,
                &photo,
                "exif",
                "pillow",
                &json!({"камера": "Canon"}),
                &ResultMeta::default(),
            )?;
            assert_eq!(
                get_result(con, &photo, "exif")?,
                Some(json!({"камера": "Canon"}))
            );
            assert_eq!(get_result(con, &photo, "text")?, None);
            Ok(())
        })
        .unwrap();
}
