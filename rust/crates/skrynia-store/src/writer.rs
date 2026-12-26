//! The one writer thread of an archive.
//!
//! The interface must never wait on the core (the user's requirement of 2026-12-12). So every write goes
//! through one thread that owns the only writing connection and takes jobs from two queues: the user's own
//! actions always run before background work. Each job is one short transaction. Readers use their own
//! connections ([`crate::Archive::reader`]) and, with SQLite in WAL mode, never wait for the writer.
//!
//! [`Writer::submit`] returns at once with a [`Pending`] handle; the caller may wait on it, poll it, or
//! drop it.

use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;

use rusqlite::Connection;

use crate::archive::in_transaction;
use crate::{Archive, Error, Result};

/// Which queue a write goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    /// The user's own action: runs before any queued background work.
    User,
    /// Work the archive does by itself: recognition, regrouping, relearning.
    Background,
}

type Job = Box<dyn FnOnce(&Connection) + Send>;

/// Runs at the end of every write, inside its transaction ([`Writer::before_commit`]).
pub type BeforeCommit = Box<dyn Fn(&Connection) + Send + Sync>;

#[derive(Default)]
struct Queues {
    user: VecDeque<Job>,
    background: VecDeque<Job>,
    closed: bool,
}

struct Shared {
    queues: Mutex<Queues>,
    ready: Condvar,
    /// Goes up by one after every job that changed the archive, before its caller hears the result, so a
    /// read made after a write never takes an answer kept from before it ([`Writer::generation`]).
    generation: Arc<AtomicU64>,
    /// See [`Writer::before_commit`].
    last: Arc<OnceLock<BeforeCommit>>,
}

/// The result of a submitted write, delivered when its transaction has committed or rolled back.
pub struct Pending<T>(mpsc::Receiver<Result<T>>);

impl<T> Pending<T> {
    /// Wait for the result.
    pub fn wait(self) -> Result<T> {
        self.0.recv().unwrap_or(Err(Error::WriterStopped))
    }

    /// The result if it is ready; `None` while the job still waits or runs.
    pub fn try_get(&self) -> Option<Result<T>> {
        match self.0.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Error::WriterStopped)),
        }
    }
}

/// Owns the archive's writing connection on its own thread.
pub struct Writer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    path: PathBuf,
}

impl Writer {
    /// Start the writer thread; it takes over the archive's writing connection.
    pub fn start(archive: Archive) -> Self {
        let (con, path) = archive.into_connection();
        let shared = Arc::new(Shared {
            queues: Mutex::new(Queues::default()),
            ready: Condvar::new(),
            generation: Arc::new(AtomicU64::new(0)),
            last: Arc::new(OnceLock::new()),
        });
        let worker = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("skrynia-writer".into())
            .spawn(move || run(con, &worker))
            .expect("the writer thread starts");
        Self {
            shared,
            thread: Some(thread),
            path,
        }
    }

    /// The archive file, to open readers on.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Have `f` run at the end of every write from now on, in the same transaction as the write (the journal of
    /// changes writes its entries there). Whatever goes wrong in it is its own to undo: the write commits.
    /// Only the first call counts.
    pub fn before_commit(&self, f: BeforeCommit) {
        let _ = self.shared.last.set(f);
    }

    /// Queue a write. `job` runs in one `BEGIN IMMEDIATE` transaction on the writer thread; it commits when
    /// the job returns `Ok` and rolls back otherwise (also if the job panics).
    pub fn submit<T, F>(&self, priority: Priority, job: F) -> Pending<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        self.queue(priority, true, job)
    }

    /// [`Writer::submit`] for a write that changes nothing the window shows: [`Writer::generation`] stays.
    pub fn submit_quietly<T, F>(&self, priority: Priority, job: F) -> Pending<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        self.queue(priority, false, job)
    }

    fn queue<T, F>(&self, priority: Priority, shown: bool, job: F) -> Pending<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        let (send, receive) = mpsc::channel();
        let generation = Arc::clone(&self.shared.generation);
        let last = Arc::clone(&self.shared.last);
        let wrapped: Job = Box::new(move |con| {
            let before = con.total_changes();
            let job = |con: &Connection| {
                let value = job(con)?;
                if let Some(f) = last.get() {
                    f(con);
                }
                Ok(value)
            };
            let outcome = catch_unwind(AssertUnwindSafe(|| in_transaction(con, job)));
            let result = outcome.unwrap_or_else(|_| {
                if !con.is_autocommit() {
                    let _ = con.execute_batch("ROLLBACK");
                }
                Err(Error::JobPanicked)
            });
            if shown && con.total_changes() != before {
                generation.fetch_add(1, Ordering::SeqCst);
            }
            let _ = send.send(result);
        });
        {
            let mut queues = self.shared.queues.lock().expect("writer queues");
            if queues.closed {
                drop(queues);
                let (send, receive) = mpsc::channel();
                let _ = send.send(Err(Error::WriterStopped));
                return Pending(receive);
            }
            match priority {
                Priority::User => queues.user.push_back(wrapped),
                Priority::Background => queues.background.push_back(wrapped),
            }
        }
        self.shared.ready.notify_one();
        Pending(receive)
    }

    /// How many jobs have changed the archive since the writer started. Equal numbers mean nothing was
    /// written in between, so a page read at one of them still holds.
    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::SeqCst)
    }

    /// Jobs still waiting: (user, background).
    pub fn waiting(&self) -> (usize, usize) {
        let queues = self.shared.queues.lock().expect("writer queues");
        (queues.user.len(), queues.background.len())
    }

    /// Finish the queued jobs and stop the thread.
    pub fn close(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        self.shared.queues.lock().expect("writer queues").closed = true;
        self.shared.ready.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(con: Connection, shared: &Shared) {
    loop {
        let job = {
            let mut queues = shared.queues.lock().expect("writer queues");
            loop {
                if let Some(job) = queues
                    .user
                    .pop_front()
                    .or_else(|| queues.background.pop_front())
                {
                    break Some(job);
                }
                if queues.closed {
                    break None;
                }
                queues = shared.ready.wait(queues).expect("writer queues");
            }
        };
        match job {
            Some(job) => job(&con),
            None => return,
        }
    }
}
