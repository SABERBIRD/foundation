//! The device check: on a new device (and when its hardware changes) Скриня looks at what the device is
//! ([`probe`]), runs short speed tests on tiny bundled inputs ([`bench`]) and proposes, for each job, the
//! model, its precision and where it runs ([`profile`]). The user sees the proposal in plain words and
//! confirms it or picks otherwise, job by job ([`state`]); nothing switches without their word, and a
//! later check only proposes. Nothing is downloaded: the check measures what is there and says which
//! models to put in with the setup step.

pub mod bench;
pub mod probe;
pub mod profile;
pub mod state;

pub use bench::Bench;
pub use probe::Probe;
pub use profile::{choose, options, Job, Pick, Profile};
pub use state::{State, Status};
