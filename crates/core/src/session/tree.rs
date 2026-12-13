//! Arena-backed branching message tree used by [`super::Session`].

use std::collections::HashMap;

use super::message::Message;

/// Index into the `MessageTree` arena, identifying a single node.
pub type NodeId = usize;

/// An arena-allocated node in the message tree, holding one message and its parent/child links.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub message: Message,
}

/// Arena-backed branching message tree where `/retry` and `/edit` create sibling branches.
///
/// Nodes are stored in a flat `Vec<Node>` indexed by `NodeId`. The `head` points to the
/// currently active leaf. `preferred_child` tracks which branch was last visited at each
/// fork so that `switch_to` can restore the user's previous path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MessageTree {
    nodes: Vec<Node>,
    head: Option<NodeId>,
    preferred_child: HashMap<NodeId, NodeId>,
    /// The path from the start to `head`, kept in step with it by [`Self::set_head`].
    branch_ids: Vec<NodeId>,
}

impl MessageTree {
    pub fn new() -> Self {
        Self::default()
    }

    /// A tree of `nodes`, each at the index its id gives. A `head` that names no node is none,
    /// a branch choice that names no child of its parent is dropped, and without any choice the
    /// branch that ends in `head` is the one chosen.
    pub fn from_parts(
        nodes: Vec<Node>,
        head: Option<NodeId>,
        mut preferred_child: HashMap<NodeId, NodeId>,
    ) -> Self {
        let head = head.filter(|&id| id < nodes.len());
        preferred_child.retain(|&parent, child| {
            *child < nodes.len()
                && nodes
                    .get(parent)
                    .is_some_and(|node| node.children.contains(child))
        });
        let branch_ids = path_to(&nodes, head);
        let mut tree = Self {
            nodes,
            head,
            preferred_child,
            branch_ids,
        };
        if tree.preferred_child.is_empty() {
            tree.prefer_current_branch();
        }
        tree
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(id)
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn preferred_child_map(&self) -> &HashMap<NodeId, NodeId> {
        &self.preferred_child
    }

    pub fn head(&self) -> Option<NodeId> {
        self.head
    }

    pub fn set_head(&mut self, id: Option<NodeId>) {
        self.head = id;
        self.branch_ids = path_to(&self.nodes, id);
        self.prefer_current_branch();
    }

    fn prefer_current_branch(&mut self) {
        let choices = self.branch_ids.windows(2).map(|pair| (pair[0], pair[1]));
        self.preferred_child.extend(choices);
    }

    pub fn push(&mut self, parent: Option<NodeId>, message: Message) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(Node {
            id,
            parent,
            children: Vec::new(),
            message,
        });
        if let Some(parent) = parent {
            self.nodes[parent].children.push(id);
        }
        self.set_head(Some(id));
        id
    }

    pub fn branch_path(&self) -> Vec<&Message> {
        self.branch_ids
            .iter()
            .map(|&id| &self.nodes[id].message)
            .collect()
    }

    pub fn current_branch_ids(&self) -> &[NodeId] {
        &self.branch_ids
    }

    pub fn switch_to(&mut self, id: NodeId) {
        if id >= self.nodes.len() {
            return;
        }
        let mut current = id;
        while !self.nodes[current].children.is_empty() {
            current = self
                .preferred_child
                .get(&current)
                .filter(|&&c| self.nodes[current].children.contains(&c))
                .copied()
                .unwrap_or(self.nodes[current].children[0]);
        }
        self.set_head(Some(current));
    }

    /// The messages that share a parent with `id`, itself included, in the order they were added.
    /// Messages without a parent share the session's start, and every one of them counts, even
    /// one that was never answered and is not on the visible branch: no branch is ever dropped.
    pub fn siblings_of(&self, id: NodeId) -> Vec<NodeId> {
        let Some(node) = self.nodes.get(id) else {
            return Vec::new();
        };
        match node.parent {
            Some(pid) => self.nodes[pid].children.clone(),
            None => self
                .nodes
                .iter()
                .filter(|n| n.parent.is_none())
                .map(|n| n.id)
                .collect(),
        }
    }
}

/// The ids from the start of the tree to `leaf`, or nothing for no leaf. Stops after as many
/// steps as there are nodes, so damaged parent links that form a loop still end.
fn path_to(nodes: &[Node], leaf: Option<NodeId>) -> Vec<NodeId> {
    let mut path: Vec<NodeId> =
        std::iter::successors(leaf, |&id| nodes.get(id).and_then(|node| node.parent))
            .take(nodes.len())
            .collect();
    path.reverse();
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Role;

    struct BranchingIds {
        branch_parent: NodeId,
        left_branch: NodeId,
    }

    fn build_branching_tree() -> (MessageTree, BranchingIds) {
        let mut tree = MessageTree::new();
        let root = tree.push(None, Message::new(Role::User, "root".to_owned()));
        let intro = tree.push(
            Some(root),
            Message::new(Role::Assistant, "intro".to_owned()),
        );
        let branch_parent = tree.push(
            Some(intro),
            Message::new(Role::User, "branch here".to_owned()),
        );

        let left_branch = tree.push(
            Some(branch_parent),
            Message::new(Role::Assistant, "left branch".to_owned()),
        );

        let right_branch = tree.push(
            Some(branch_parent),
            Message::new(Role::Assistant, "right branch".to_owned()),
        );
        let right_user = tree.push(
            Some(right_branch),
            Message::new(Role::User, "right follow-up".to_owned()),
        );
        tree.push(
            Some(right_user),
            Message::new(Role::Assistant, "right leaf".to_owned()),
        );

        (
            tree,
            BranchingIds {
                branch_parent,
                left_branch,
            },
        )
    }

    #[test]
    fn switching_to_a_message_restores_the_branch_last_chosen_below_it() {
        let (mut tree, ids) = build_branching_tree();
        let right_leaf = tree.head();

        tree.switch_to(ids.branch_parent);
        assert_eq!(tree.head(), right_leaf);

        tree.switch_to(ids.left_branch);
        tree.switch_to(ids.branch_parent);
        assert_eq!(tree.head(), Some(ids.left_branch));
    }

    #[test]
    fn a_tree_from_parts_drops_a_head_and_branch_choices_that_name_no_message() {
        let (tree, ids) = build_branching_tree();
        let right_branch = tree.current_branch_ids()[3];
        let choices = [
            (ids.branch_parent, right_branch),
            (ids.left_branch, right_branch),
            (ids.branch_parent + 1, 99),
            (99, 0),
        ];

        let loaded =
            MessageTree::from_parts(tree.nodes().to_vec(), Some(99), HashMap::from(choices));

        assert_eq!(loaded.head(), None);
        assert!(loaded.current_branch_ids().is_empty());
        assert_eq!(
            loaded.preferred_child_map(),
            &HashMap::from([(ids.branch_parent, right_branch)])
        );
    }

    #[test]
    fn a_tree_from_parts_without_branch_choices_follows_the_branch_of_its_head() {
        let (tree, ids) = build_branching_tree();

        let mut loaded =
            MessageTree::from_parts(tree.nodes().to_vec(), tree.head(), HashMap::new());
        loaded.switch_to(ids.branch_parent);

        assert_eq!(loaded.head(), tree.head());
    }

    #[test]
    fn an_unknown_node_has_no_siblings() {
        let mut tree = MessageTree::new();
        tree.push(None, Message::new(Role::User, "first root".into()));
        tree.push(None, Message::new(Role::User, "second root".into()));

        assert!(tree.siblings_of(99).is_empty());
    }

    #[test]
    fn a_first_message_nobody_answered_still_counts_as_a_sibling_after_switching_away() {
        let mut tree = MessageTree::new();
        let abandoned = tree.push(None, Message::new(Role::User, "abandoned".to_owned()));
        let kept = tree.push(None, Message::new(Role::User, "kept".to_owned()));
        tree.push(
            Some(kept),
            Message::new(Role::Assistant, "answer".to_owned()),
        );

        assert_eq!(tree.siblings_of(abandoned), [abandoned, kept]);
        assert_eq!(tree.siblings_of(kept), [abandoned, kept]);
    }

    #[test]
    fn the_current_branch_is_the_path_to_the_head() {
        let mut tree = MessageTree::new();
        let root = tree.push(None, Message::new(Role::User, "root".into()));
        let left = tree.push(Some(root), Message::new(Role::Assistant, "left".into()));
        let right = tree.push(Some(root), Message::new(Role::Assistant, "right".into()));
        assert_eq!(tree.current_branch_ids(), [root, right]);

        tree.set_head(Some(left));
        assert_eq!(tree.current_branch_ids(), [root, left]);

        tree.set_head(None);
        assert!(tree.current_branch_ids().is_empty());
    }
}
