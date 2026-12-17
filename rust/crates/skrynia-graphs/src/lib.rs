//! Graphs between files, their fusion into events and same-thing groups, series, and label suggestions
//! spread through the graphs (Python: `facts`, `graphs`, `fusion`, `series`, `checks`).

// Tuples mirror the Python records; level runs are a list of ranges even when there is one.
#![allow(clippy::type_complexity, clippy::single_range_in_vec_init)]

pub mod facts;
pub mod fields;
pub mod fusion;
pub mod graphs;
pub mod labelcheck;
pub mod numeric;
pub mod rng;
pub mod series;
pub mod suggest;
pub mod weigh;
