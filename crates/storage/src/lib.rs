//! Database persistence layer for Adamantine Chat: schema, migrations, and repositories.

#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod db;
pub mod error;
pub mod search;

pub use error::{DbError, ObjectKind};
