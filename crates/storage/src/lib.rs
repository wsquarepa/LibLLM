//! Database persistence layer for Adamantine Chat: schema, migrations, and repositories.

pub mod db;
pub mod error;
pub mod search;

pub use error::DbError;
