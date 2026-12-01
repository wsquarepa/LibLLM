//! Process exit codes for `admc`.

pub const FAILURE: i32 = 1;
pub const INVALID_REQUEST: i32 = 2;
pub const USER_DECLINED: i32 = 2;
pub const SCHEMA_MISMATCH: i32 = 3;
pub const WRITER_LOCK: i32 = 4;
pub const SCHEMA_OUTDATED: i32 = 5;
