//! Loading sessions and selecting message branches from persisted search hits.

use adamantine_core::session::{MessageTree, NodeId, Session};
use adamantine_storage::db::Database;
use adamantine_storage::search::SearchHit;

#[derive(Debug)]
pub enum JumpError {
    Save(anyhow::Error),
    Load(anyhow::Error),
    MissingNode,
    MissingSession,
}

impl std::fmt::Display for JumpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Save(e) => write!(f, "save failed: {e}"),
            Self::Load(e) => write!(f, "load failed: {e}"),
            Self::MissingNode => f.write_str("hit message no longer exists"),
            Self::MissingSession => f.write_str("hit session no longer exists"),
        }
    }
}

impl std::error::Error for JumpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Save(e) | Self::Load(e) => e.source(),
            Self::MissingNode | Self::MissingSession => None,
        }
    }
}

/// Loads a search result's session, distinguishing deleted sessions from storage failures.
/// Returns `JumpError::Load` without a database or on a storage error.
pub fn load_search_session(db: Option<&Database>, session_id: &str) -> Result<Session, JumpError> {
    let db = db.ok_or_else(|| JumpError::Load(anyhow::anyhow!("no database")))?;
    db.load_session(session_id).map_err(|err| {
        let msg = format!("{err}");
        if msg.contains("not found") || msg.contains("no rows") {
            JumpError::MissingSession
        } else {
            JumpError::Load(err.into())
        }
    })
}

/// Switches to a search result's branch and returns its message node ID.
/// Returns `JumpError::MissingNode` when the result no longer exists.
pub fn jump_to_search_hit(session: &mut Session, hit: &SearchHit) -> Result<NodeId, JumpError> {
    let node_id =
        find_node_for_message(&session.tree, hit.message_id).ok_or(JumpError::MissingNode)?;
    if session.tree.head() != Some(node_id) {
        session.tree.switch_to(node_id);
    }
    Ok(node_id)
}

fn find_node_for_message(tree: &MessageTree, message_id: i64) -> Option<NodeId> {
    let target = usize::try_from(message_id).ok()?;
    tree.nodes().iter().find(|n| n.id == target).map(|n| n.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use adamantine_core::session::{Message, Role};

    #[test]
    fn find_node_for_existing_message_id() {
        let mut tree = MessageTree::new();
        let id = tree.push(None, Message::new(Role::User, "hello".into()));
        let found = find_node_for_message(&tree, id as i64);
        assert_eq!(found, Some(id));
    }

    #[test]
    fn find_node_for_missing_message_id_returns_none() {
        let tree = MessageTree::new();
        let found = find_node_for_message(&tree, 99);
        assert_eq!(found, None);
    }

    #[test]
    fn find_node_for_negative_message_id_returns_none() {
        let tree = MessageTree::new();
        let found = find_node_for_message(&tree, -1);
        assert_eq!(found, None);
    }
}
