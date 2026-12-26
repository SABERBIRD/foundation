//! Label rules of Скриня that need no database.
//!
//! These functions give exactly the answers of their Python counterparts, because the archive's
//! triggers call them from both languages and a record must not depend on which side wrote it:
//!
//! - [`name_key`]: `skrynia.label_schema.name_key`, SQL `label_name_key`;
//! - [`membership_source`]: `skrynia.uuid_labels.source`, SQL `membership_source`;
//! - [`slice_name`]: `skrynia.label_schema.slice_name`, SQL `legacy_slice`.
//!
//! The answers are checked against a table produced by the Python code
//! (`rust/fixtures/python_reference.json`).

mod name_key;
mod source;
pub mod tree;

pub use name_key::name_key;
pub use source::{is_service_role, membership_source, SourceError, SERVICE_ROLES};
pub use tree::{branch_of, slice_name};

/// The service label for files the archive is unsure about.
pub const UNCERTAIN: &str = "Невпевнено";
/// The service label for files whose content could not be read.
pub const UNPARSED: &str = "Вміст не розібрано";
/// The service label for sensitive files.
pub const SENSITIVE: &str = "Чутливе";
