//! The UUIDs a migration mints for rows that existed before their kind was keyed by UUID
//! (ADR-0018).

use uuid::{Uuid, uuid};

/// ADR-0018's application namespace for migrated row UUIDs.
const APPLICATION_NAMESPACE: Uuid = uuid!("340fecf1-477f-419a-81eb-26945ab16a16");

/// The UUID a migration gives the row of `kind` that was keyed by `slug`: UUIDv5 of the
/// application namespace and `<kind>:<slug>`, so re-running the migration on a restored older
/// backup gives the row the same UUID and references to it held outside the database still hold.
pub fn migrated_id(kind: &str, slug: &str) -> Uuid {
    Uuid::new_v5(&APPLICATION_NAMESPACE, format!("{kind}:{slug}").as_bytes())
}
