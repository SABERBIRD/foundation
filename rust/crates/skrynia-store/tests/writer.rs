//! The interface never waits on the core: the user's writes go first, readers never wait for the writer.

mod common;

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{add_file, db_path, new_archive};
use rusqlite::params;
use skrynia_store::{now, Archive, Error, Priority, Writer};

#[test]
fn the_users_write_runs_before_queued_background_work() {
    let (_dir, archive) = new_archive();
    let writer = Writer::start(archive);
    let order = Arc::new(Mutex::new(Vec::new()));
    let (release, gate) = mpsc::channel::<()>();
    let (started, wait_started) = mpsc::channel::<()>();
    // Hold the writer busy so that the next jobs queue up behind it.
    let busy = writer.submit(Priority::Background, move |_| {
        started.send(()).unwrap();
        gate.recv().ok();
        Ok(())
    });
    wait_started.recv().unwrap();
    let mut pending = Vec::new();
    for name in ["background 1", "background 2", "user"] {
        let order = Arc::clone(&order);
        let priority = if name == "user" {
            Priority::User
        } else {
            Priority::Background
        };
        pending.push(writer.submit(priority, move |_| {
            order.lock().unwrap().push(name);
            Ok(())
        }));
    }
    assert_eq!(writer.waiting(), (1, 2));
    release.send(()).unwrap();
    busy.wait().unwrap();
    for p in pending {
        p.wait().unwrap();
    }
    assert_eq!(
        *order.lock().unwrap(),
        vec!["user", "background 1", "background 2"]
    );
}

/// The Python app failed here: trashing a file while the background queue ran gave "database is locked".
#[test]
fn a_user_write_succeeds_quickly_while_background_work_runs() {
    let (dir, mut archive) = new_archive();
    let photo = archive.write(|con| Ok(add_file(con, 'a'))).unwrap();
    let writer = Writer::start(archive);
    let background: Vec<_> = (0..300)
        .map(|i| {
            writer.submit(Priority::Background, move |con| {
                std::thread::sleep(Duration::from_millis(2));
                con.execute(
                    "INSERT INTO results(file_id,step,model,data,created_at) VALUES(?, 'bench', ?, '{}', ?)",
                    params!["a".repeat(64), format!("job {i}"), now()],
                )?;
                Ok(())
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(20));
    let started = Instant::now();
    let trashed = writer.submit(Priority::User, move |con| {
        Ok(con.execute(
            "UPDATE files SET trashed_at=? WHERE id=?",
            params![now(), photo],
        )?)
    });
    assert_eq!(trashed.wait().unwrap(), 1);
    let waited = started.elapsed();
    let (_, still_queued) = writer.waiting();
    assert!(
        still_queued > 100,
        "the user's write waited for the background queue ({still_queued} left)"
    );
    assert!(
        waited < Duration::from_millis(500),
        "the user's write took {waited:?}"
    );
    // A reader sees the trashed file at once, while background writes continue.
    let reader = Archive::reader(db_path(&dir)).unwrap();
    let trashed: i64 = reader
        .query_row(
            "SELECT COUNT(*) FROM files WHERE trashed_at IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(trashed, 1);
    for job in background {
        job.wait().unwrap();
    }
}

#[test]
fn readers_do_not_wait_for_an_open_write() {
    let (dir, archive) = new_archive();
    let writer = Writer::start(archive);
    let (opened, wait_open) = mpsc::channel::<()>();
    let (release, gate) = mpsc::channel::<()>();
    let long = writer.submit(Priority::Background, move |con| {
        add_file(con, 'b');
        opened.send(()).unwrap();
        gate.recv().ok();
        Ok(())
    });
    wait_open.recv().unwrap();
    let reader = Archive::reader(db_path(&dir)).unwrap();
    let started = Instant::now();
    let files: i64 = reader
        .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))
        .unwrap();
    assert!(started.elapsed() < Duration::from_millis(200));
    assert_eq!(files, 0, "the reader sees only committed data");
    release.send(()).unwrap();
    long.wait().unwrap();
    let files: i64 = reader
        .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))
        .unwrap();
    assert_eq!(files, 1);
}

#[test]
fn a_failed_or_panicking_job_rolls_back_and_the_writer_goes_on() {
    let (dir, archive) = new_archive();
    let writer = Writer::start(archive);
    let failed = writer.submit(Priority::User, |con| -> skrynia_store::Result<()> {
        add_file(con, 'c');
        Err(Error::NotInTransaction)
    });
    assert!(failed.wait().is_err());
    let panicked = writer.submit(Priority::User, |con| -> skrynia_store::Result<()> {
        add_file(con, 'd');
        panic!("a bug in a job");
    });
    assert!(matches!(panicked.wait(), Err(Error::JobPanicked)));
    writer
        .submit(Priority::User, |con| Ok(add_file(con, 'e')))
        .wait()
        .unwrap();
    writer.close();
    let reader = Archive::reader(db_path(&dir)).unwrap();
    let ids: Vec<String> = reader
        .prepare("SELECT substr(id,1,1) FROM files ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(ids, vec!["e"]);
}
