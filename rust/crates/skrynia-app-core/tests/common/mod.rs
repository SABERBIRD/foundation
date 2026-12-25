#![allow(dead_code)]

use std::path::Path;

use rusqlite::Connection;

/// Make the database one of an older version of the program, schema 8 or 10, with the same files, places and labels
/// (without what is said of files with labels). Nothing has it open.
pub fn as_schema(db: &Path, version: i64) {
    let old = db.with_extension("old");
    let con = Connection::open(&old).unwrap();
    skrynia_store::functions::register(&con).unwrap();
    con.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    con.execute_batch(skrynia_store::SCHEMA_SQL).unwrap();
    match version {
        8 => con
            .execute_batch(
                "DROP VIEW applied_statements; DROP VIEW applied_file_labels; DROP VIEW event_candidates;
                 DROP VIEW finding_candidates; DROP TABLE previously_adopted_events; DROP TABLE label_aliases;",
            )
            .unwrap(),
        _ => con.execute_batch(skrynia_store::SCHEMA_10_SQL).unwrap(),
    }
    con.execute("ATTACH ? AS now", [db.to_string_lossy()]).unwrap();
    let copy = |table: &str| {
        let columns: String = con
            .query_row(
                "SELECT group_concat(a.name) FROM pragma_table_info(?1,'main') a JOIN pragma_table_info(?1,'now') b ON a.name=b.name",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        con.execute(&format!("INSERT OR REPLACE INTO main.{table}({columns}) SELECT {columns} FROM now.{table}"), []).unwrap();
    };
    for table in ["nodes", "users", "volumes", "batches", "files", "locations", "origins", "labels", "tasks", "meta"] {
        copy(table);
    }
    // the tables the program makes beside the schema when it needs them
    let more: Vec<(String, String)> = con
        .prepare("SELECT name,sql FROM now.sqlite_master WHERE type='table' AND (name LIKE 'log\\_%' ESCAPE '\\' OR name IN ('bin_stays','extra_places'))")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    for (name, sql) in more {
        con.execute_batch(&sql).unwrap();
        copy(&name);
    }
    // one column said both "in the bin" and "not in the folder", and the rest was in `extra`
    con.execute_batch(
        "UPDATE main.files SET extra=json_set(files.extra,'$.trash_from',json(n.trash_from)) FROM now.files n
             WHERE n.id=files.id AND n.trash_from IS NOT NULL;
         UPDATE main.files SET trashed_at=coalesce(files.trashed_at,n.gone_at),extra=json_set(files.extra,'$.gone',n.gone_at)
             FROM now.files n WHERE n.id=files.id AND n.gone_at IS NOT NULL;",
    )
    .unwrap();
    con.execute("UPDATE main.meta SET value=? WHERE key='schema_version'", [version.to_string()]).unwrap();
    con.execute_batch("DETACH now").unwrap();
    drop(con);
    for end in ["-wal", "-shm"] {
        let mut p = db.as_os_str().to_owned();
        p.push(end);
        let _ = std::fs::remove_file(p);
    }
    std::fs::rename(old, db).unwrap();
}
