//! Syntax tree types (Phase 0 - Tri-sync): bit ranges, syntax nodes and the tree that maps a
//! bit offset back to the field it belongs to.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Bit range in the bitstream (start_bit, end_bit)
///
/// Bit offsets are absolute from the start of the file.
/// Range is [start, end) - i.e., start is inclusive, end is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BitRange {
    pub start_bit: u64,
    pub end_bit: u64,
}

impl BitRange {
    pub fn new(start_bit: u64, end_bit: u64) -> Self {
        Self { start_bit, end_bit }
    }

    /// Returns true if this range contains the given bit offset
    pub fn contains(&self, bit_offset: u64) -> bool {
        self.start_bit <= bit_offset && bit_offset < self.end_bit
    }

    /// Returns true if this range fully contains another range
    pub fn contains_range(&self, other: &BitRange) -> bool {
        self.start_bit <= other.start_bit && other.end_bit <= self.end_bit
    }

    /// Returns the size in bits; an inverted range (`end_bit < start_bit`, possible through the
    /// public fields or deserialisation) is empty, so 0
    pub fn size_bits(&self) -> u64 {
        self.end_bit.saturating_sub(self.start_bit)
    }

    /// Returns the byte offset (start_bit / 8)
    pub fn byte_offset(&self) -> u64 {
        self.start_bit / 8
    }
}

/// Syntax node identifier (unique within a SyntaxModel)
pub type SyntaxNodeId = String;

/// Syntax node representing a parsed field in the bitstream
///
/// Per TRI_SYNC_CONTRACT.md:
/// - Each node has a bit_range indicating its position in the bitstream
/// - Nodes form a tree structure via parent/children relationships
/// - The tightest containing node is used for reverse mapping (Hex → Syntax)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyntaxNode {
    /// Unique identifier for this node
    pub node_id: SyntaxNodeId,

    /// Bit range this node occupies [start, end)
    pub bit_range: BitRange,

    /// Field name (e.g., "obu_type", "frame_width_minus_1")
    pub field_name: String,

    /// Parsed value as string (e.g., "3", "0x1F", "FRAME_HEADER")
    /// None for container nodes that don't have a direct value
    pub value: Option<String>,

    /// Parent node ID (None for root)
    pub parent: Option<SyntaxNodeId>,

    /// Child node IDs
    pub children: Vec<SyntaxNodeId>,

    /// Tree depth (0 for root)
    pub depth: usize,
}

impl SyntaxNode {
    /// Create a new syntax node
    pub fn new(
        node_id: SyntaxNodeId,
        bit_range: BitRange,
        field_name: String,
        value: Option<String>,
        parent: Option<SyntaxNodeId>,
        depth: usize,
    ) -> Self {
        Self {
            node_id,
            bit_range,
            field_name,
            value,
            parent,
            children: Vec::new(),
            depth,
        }
    }

    /// Add a child to this node
    pub fn add_child(&mut self, child_id: SyntaxNodeId) {
        self.children.push(child_id);
    }
}

/// Syntax model for a parsed unit (e.g., one OBU)
///
/// Contains the complete syntax tree with bit-level positioning.
/// Used for Syntax Tree panel and Tri-sync.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyntaxModel {
    /// All nodes indexed by node_id
    pub nodes: HashMap<SyntaxNodeId, SyntaxNode>,

    /// Root node ID
    pub root_id: SyntaxNodeId,

    /// Unit key this syntax belongs to
    pub unit_key: String,

    /// Children added before their parent, by parent id, in the order they were added; moved
    /// into the parent's `children` when it is added. Not serialized: a model read back has
    /// its links already in `children`.
    #[serde(skip)]
    pending_children: HashMap<SyntaxNodeId, Vec<SyntaxNodeId>>,
}

impl SyntaxModel {
    /// Create a new empty syntax model
    pub fn new(root_id: SyntaxNodeId, unit_key: String) -> Self {
        Self {
            nodes: HashMap::new(),
            root_id,
            unit_key,
            pending_children: HashMap::new(),
        }
    }

    /// Adds a node and links it under `node.parent` (#884).
    ///
    /// Nodes may come in any order: a child added before its parent is kept aside and joins
    /// the parent's `children` when the parent is added (it used to be dropped from the tree).
    /// Either way a node's `children` lists its children in the order they were added (after
    /// any the caller put in `node.children` itself, without repeating one). A child whose
    /// parent never comes stays in `nodes`, reachable by id and by bit range, but in no
    /// `children` list; so does a node that names itself as parent. Ids are unique: adding an
    /// id again replaces that node.
    pub fn add_node(&mut self, mut node: SyntaxNode) {
        if let Some(waiting) = self.pending_children.remove(&node.node_id) {
            for child in waiting {
                if !node.children.contains(&child) {
                    node.children.push(child);
                }
            }
        }
        if let Some(parent_id) = node.parent.as_ref().filter(|p| **p != node.node_id) {
            match self.nodes.get_mut(parent_id) {
                Some(parent_node) => parent_node.add_child(node.node_id.clone()),
                None => self
                    .pending_children
                    .entry(parent_id.clone())
                    .or_default()
                    .push(node.node_id.clone()),
            }
        }

        self.nodes.insert(node.node_id.clone(), node);
    }

    /// Get a node by ID
    pub fn get_node(&self, node_id: &str) -> Option<&SyntaxNode> {
        self.nodes.get(node_id)
    }

    /// Find the tightest node containing a bit range
    ///
    /// Per TRI_SYNC_CONTRACT.md Section 3:
    /// 1. Find all nodes whose bit_range fully contains `bit_range`
    /// 2. Choose the smallest containing node (tightest range)
    /// 3. If multiple nodes have identical range, choose deepest
    /// 4. If still tied, choose lexicographically smallest node_id
    pub fn find_nearest_node(&self, bit_range: &BitRange) -> Option<&SyntaxNode> {
        let mut candidates: Vec<&SyntaxNode> = self
            .nodes
            .values()
            .filter(|node| node.bit_range.contains_range(bit_range))
            .collect();

        if candidates.is_empty() {
            // No containing node - find nearest by distance to start
            return self.find_nearest_by_distance(bit_range);
        }

        // Sort by:
        // 1. Range size (ascending - smallest first)
        // 2. Depth (descending - deepest first)
        // 3. node_id (lexicographic - stable tie-breaker)
        candidates.sort_by(|a, b| {
            let size_a = a.bit_range.size_bits();
            let size_b = b.bit_range.size_bits();

            size_a
                .cmp(&size_b)
                .then_with(|| b.depth.cmp(&a.depth))
                .then_with(|| a.node_id.cmp(&b.node_id))
        });

        candidates.first().copied()
    }

    /// Find nearest node by minimal distance to `bit_range`
    ///
    /// Equal distances are broken like containing nodes in `find_nearest_node`: smallest range,
    /// then deepest, then lexicographically smallest node_id.
    fn find_nearest_by_distance(&self, bit_range: &BitRange) -> Option<&SyntaxNode> {
        let distance = |node: &SyntaxNode| {
            if node.bit_range.end_bit <= bit_range.start_bit {
                // Node is before target
                bit_range.start_bit.saturating_sub(node.bit_range.end_bit)
            } else if node.bit_range.start_bit >= bit_range.end_bit {
                // Node is after target
                node.bit_range.start_bit.saturating_sub(bit_range.end_bit)
            } else {
                // Overlap (shouldn't happen if contains_range returned false)
                0
            }
        };
        self.nodes.values().min_by(|a, b| {
            distance(a)
                .cmp(&distance(b))
                .then_with(|| a.bit_range.size_bits().cmp(&b.bit_range.size_bits()))
                .then_with(|| b.depth.cmp(&a.depth))
                .then_with(|| a.node_id.cmp(&b.node_id))
        })
    }

    /// Get all leaf nodes (nodes with no children)
    pub fn leaf_nodes(&self) -> Vec<&SyntaxNode> {
        self.nodes
            .values()
            .filter(|node| node.children.is_empty())
            .collect()
    }

    /// Get the root node
    pub fn root_node(&self) -> Option<&SyntaxNode> {
        self.get_node(&self.root_id)
    }
}
