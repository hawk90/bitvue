//! Core types for bitstream analysis

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Chroma format (subsampling) used across video codecs.
///
/// This enum represents the chroma subsampling format used in video streams.
/// Values correspond to the chroma_format_idc values used in HEVC (H.265) and VVC (H.266).
/// - HEVC: See ITU-T H.265 Section 7.4.3.2.1 (chroma_format_idc)
/// - VVC: See ITU-T H.266 Section 7.4.3.2.1 (sps_chroma_format_idc)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChromaFormat {
    /// Monochrome (no chroma)
    Monochrome = 0,
    /// 4:2:0 chroma subsampling (horizontal 2x, vertical 2x)
    Chroma420 = 1,
    /// 4:2:2 chroma subsampling (horizontal 2x, vertical 1x)
    Chroma422 = 2,
    /// 4:4:4 chroma (no subsampling)
    Chroma444 = 3,
}

impl ChromaFormat {
    /// Returns the chroma format from the codec's chroma_format_idc value.
    pub fn from_idc(value: u8) -> Self {
        match value {
            0 => Self::Monochrome,
            1 => Self::Chroma420,
            2 => Self::Chroma422,
            3 => Self::Chroma444,
            _ => Self::Chroma420, // Default fallback
        }
    }

    /// Returns the chroma_format_idc value.
    pub fn idc(self) -> u8 {
        self as u8
    }

    /// Returns a human-readable string representation (e.g., "4:2:0").
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Monochrome => "Monochrome",
            Self::Chroma420 => "4:2:0",
            Self::Chroma422 => "4:2:2",
            Self::Chroma444 => "4:4:4",
        }
    }

    /// Returns the horizontal subsampling factor.
    pub fn h_subsampling(self) -> u32 {
        match self {
            Self::Monochrome => 0,
            Self::Chroma420 => 2,
            Self::Chroma422 => 2,
            Self::Chroma444 => 1,
        }
    }

    /// Returns the vertical subsampling factor.
    pub fn v_subsampling(self) -> u32 {
        match self {
            Self::Monochrome => 0,
            Self::Chroma420 => 2,
            Self::Chroma422 => 1,
            Self::Chroma444 => 1,
        }
    }
}

impl From<u8> for ChromaFormat {
    fn from(value: u8) -> Self {
        Self::from_idc(value)
    }
}

impl std::fmt::Display for ChromaFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Information about a parsed bitstream
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BitstreamInfo {
    /// Codec type (e.g., "AV1", "H.264", "HEVC")
    pub codec: String,
    /// File path or identifier
    pub source: String,
    /// Total size in bytes
    pub size: u64,
    /// Sequence/stream level parameters
    pub sequence: Option<SequenceInfo>,
    /// List of frames
    pub frames: Vec<FrameInfo>,
}

/// Sequence-level information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SequenceInfo {
    /// Profile (e.g., Main, High)
    pub profile: u8,
    /// Level
    pub level: u8,
    /// Video width in pixels
    pub width: u32,
    /// Video height in pixels
    pub height: u32,
    /// Bit depth (8, 10, 12)
    pub bit_depth: u8,
    /// Chroma subsampling (e.g., "4:2:0", "4:4:4")
    pub chroma_subsampling: String,
}

/// Frame-level information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameInfo {
    /// Frame index (0-based)
    pub index: usize,
    /// Frame type
    pub frame_type: FrameType,
    /// Byte offset in the bitstream
    pub offset: u64,
    /// Size in bytes
    pub size: u64,
    /// Presentation timestamp (PTS) in container units
    pub pts: Option<u64>,
    /// Decode timestamp (DTS) in container units
    pub dts: Option<u64>,
    /// Whether this frame is shown
    pub show_frame: bool,
    /// List of blocks in this frame
    pub blocks: Vec<BlockInfo>,
}

/// Frame type enumeration
///
/// Unified frame type across all codecs (AV1, H.264/AVC, H.265/HEVC, VP9).
/// Provides codec-agnostic classification with conversion methods from codec-specific types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FrameType {
    /// Key frame (I-frame, IDR, KEY frame)
    /// - AVC: I-frame (IDR or non-IDR intra)
    /// - HEVC: I-frame (IDR or non-IDR intra)
    /// - AV1: Key frame (intra-only, no dependencies)
    /// - VP9: Key frame
    Key,
    /// Inter frame (P-frame, predicted frame)
    /// - AVC: P-frame
    /// - HEVC: P-frame
    /// - AV1: Inter frame (may use references)
    /// - VP9: Inter frame
    Inter,
    /// Bidirectional frame (B-frame, H.264/HEVC)
    /// - AVC: B-frame
    /// - HEVC: B-frame
    BFrame,
    /// Intra-only frame (not a key frame, but coded without reference to other frames)
    /// - AV1: Intra-only frame
    IntraOnly,
    /// Switch frame (allows switching between streams/sequences)
    /// - AV1: Switch frame
    /// - AVC: SI-frame (SP/SI switching)
    /// - VP9: Switch frame
    Switch,
    /// SI-frame (H.264 SP/SI switching for coded slices)
    SI,
    /// SP-frame (H.264 SP/SI switching for prediction slices)
    SP,
    /// Unknown or unrecognized frame type
    Unknown,
}

impl FrameType {
    /// Returns true if this is a key frame (I-frame)
    pub fn is_key(self) -> bool {
        matches!(self, FrameType::Key)
    }

    /// Returns true if this is an inter frame (P-frame)
    pub fn is_inter(self) -> bool {
        matches!(self, FrameType::Inter)
    }

    /// Returns true if this is a bidirectional frame (B-frame)
    pub fn is_b_frame(self) -> bool {
        matches!(self, FrameType::BFrame)
    }

    /// Returns true if this is an intra-only frame
    pub fn is_intra_only(self) -> bool {
        matches!(self, FrameType::IntraOnly)
    }

    /// Returns true if this is a switch frame
    pub fn is_switch(self) -> bool {
        matches!(self, FrameType::Switch)
    }

    /// Returns true if this is an SI frame
    pub fn is_si(self) -> bool {
        matches!(self, FrameType::SI)
    }

    /// Returns true if this is an SP frame
    pub fn is_sp(self) -> bool {
        matches!(self, FrameType::SP)
    }

    /// Returns true if this is any intra frame (Key, IntraOnly, SI, or SP)
    pub fn is_intra(self) -> bool {
        matches!(
            self,
            FrameType::Key | FrameType::IntraOnly | FrameType::SI | FrameType::SP
        )
    }

    /// Returns true if this frame can be used as a reference
    pub fn is_reference(self) -> bool {
        // Key frames are always reference frames
        // Inter frames may be reference frames (not strictly determined by type)
        // B-frames are typically not reference frames
        // SI/SP frames are switching frames, typically used as reference
        !matches!(self, FrameType::BFrame | FrameType::Unknown)
    }

    /// Returns the short name (single character)
    pub fn short_name(self) -> &'static str {
        match self {
            FrameType::Key => "I",
            FrameType::Inter => "P",
            FrameType::BFrame => "B",
            FrameType::IntraOnly => "I",
            FrameType::Switch => "S",
            FrameType::SI => "I", // SI frames are intra-coded
            FrameType::SP => "P", // SP frames are predicted
            FrameType::Unknown => "?",
        }
    }

    /// Returns the display string (alias for short_name)
    pub fn as_str(self) -> &'static str {
        self.short_name()
    }

    /// Parses a frame type from a string
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_uppercase().as_str() {
            "KEY" | "I" | "I-FRAME" => Some(FrameType::Key),
            "INTER" | "P" | "P-FRAME" => Some(FrameType::Inter),
            "B" | "B-FRAME" => Some(FrameType::BFrame),
            "INTRA_ONLY" | "INTRAONLY" => Some(FrameType::IntraOnly),
            "SWITCH" | "S" => Some(FrameType::Switch),
            "SI" => Some(FrameType::SI),
            "SP" => Some(FrameType::SP),
            "UNKNOWN" => Some(FrameType::Unknown),
            _ => None,
        }
    }

    /// Returns all frame type variants
    pub fn all() -> &'static [FrameType] {
        &[
            FrameType::Key,
            FrameType::Inter,
            FrameType::BFrame,
            FrameType::IntraOnly,
            FrameType::Switch,
            FrameType::SI,
            FrameType::SP,
            FrameType::Unknown,
        ]
    }

    /// Convert from AV1 frame type bits
    ///
    /// AV1 uses 2-bit values: 0=Key, 1=Inter, 2=IntraOnly, 3=Switch
    pub fn from_av1_bits(bits: u32) -> Self {
        match bits {
            0 => FrameType::Key,
            1 => FrameType::Inter,
            2 => FrameType::IntraOnly,
            3 => FrameType::Switch,
            _ => FrameType::Unknown,
        }
    }

    /// Convert from H.264/AVC slice type
    ///
    /// Maps AVC slice types to unified frame types
    pub fn from_avc_slice_type(slice_type: &str) -> Self {
        match slice_type {
            "I" | "IDR" => FrameType::Key,
            "SI" => FrameType::SI,
            "SP" => FrameType::SP,
            "P" | "P_FRAME" => FrameType::Inter,
            "B" | "B_FRAME" => FrameType::BFrame,
            _ => FrameType::Unknown,
        }
    }

    /// Convert from H.265/HEVC slice type
    ///
    /// Maps HEVC slice types to unified frame types
    pub fn from_hevc_slice_type(slice_type: &str) -> Self {
        match slice_type {
            "I" | "IDR" | "IRAP" => FrameType::Key,
            "P" | "P_FRAME" => FrameType::Inter,
            "B" | "B_FRAME" => FrameType::BFrame,
            _ => FrameType::Unknown,
        }
    }

    /// Convert from VP9 frame type
    ///
    /// VP9 uses: 0=Key, 1=Inter, 2=Switch
    pub fn from_vp9_mode(mode: u32) -> Self {
        match mode {
            0 => FrameType::Key,
            1 => FrameType::Inter,
            2 => FrameType::Switch,
            _ => FrameType::Unknown,
        }
    }

    /// Returns a description of the frame type
    pub fn description(self) -> &'static str {
        match self {
            FrameType::Key => {
                "Key frame (I-frame) - can be decoded without reference to other frames"
            }
            FrameType::Inter => "Inter frame (P-frame) - uses references to previous frames",
            FrameType::BFrame => {
                "Bidirectional frame (B-frame) - uses references to both past and future frames"
            }
            FrameType::IntraOnly => "Intra-only frame - all blocks use intra prediction",
            FrameType::Switch => "Switch frame - used for transitioning between different streams",
            FrameType::SI => "SI-frame (H.264) - switching frame for coded slices",
            FrameType::SP => "SP-frame (H.264) - switching frame for prediction slices",
            FrameType::Unknown => "Unknown frame type",
        }
    }
}

impl std::fmt::Display for FrameType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameType::Key => write!(f, "KEY"),
            FrameType::Inter => write!(f, "INTER"),
            FrameType::BFrame => write!(f, "B"),
            FrameType::IntraOnly => write!(f, "INTRA_ONLY"),
            FrameType::Switch => write!(f, "SWITCH"),
            FrameType::SI => write!(f, "SI"),
            FrameType::SP => write!(f, "SP"),
            FrameType::Unknown => write!(f, "UNKNOWN"),
        }
    }
}

/// Block-level information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockInfo {
    /// Block position (x, y) in pixels
    pub x: u32,
    pub y: u32,
    /// Block size (width, height)
    pub width: u32,
    pub height: u32,
    /// Prediction mode
    pub prediction_mode: PredictionMode,
    /// Quantization parameter
    pub qp: Option<u8>,
    /// Bits used for this block
    pub bits: Option<u32>,
    /// Motion vector (for inter blocks)
    pub motion_vector: Option<MotionVector>,
}

/// Prediction mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PredictionMode {
    Intra(IntraMode),
    Inter,
    Skip,
}

/// Intra prediction mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntraMode {
    DC,
    Vertical,
    Horizontal,
    Diagonal(u8), // angle
    Smooth,
    Paeth,
}

/// Motion vector
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MotionVector {
    /// Horizontal component (in 1/8 pel units)
    pub x: i16,
    /// Vertical component (in 1/8 pel units)
    pub y: i16,
    /// Reference frame index
    pub ref_frame: i8,
}

/// Overlay layer type for visualization
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OverlayLayer {
    Grid,
    BlockPartition,
    PredictionMode,
    IntraDirection,
    MotionVectors,
    ReferenceFrames,
    QpMap,
    BitsPerBlock,
    TransformType,
    Skip,
    SegmentId,
    FilmGrain,
}

impl OverlayLayer {
    pub fn all() -> &'static [OverlayLayer] {
        &[
            OverlayLayer::Grid,
            OverlayLayer::BlockPartition,
            OverlayLayer::PredictionMode,
            OverlayLayer::IntraDirection,
            OverlayLayer::MotionVectors,
            OverlayLayer::ReferenceFrames,
            OverlayLayer::QpMap,
            OverlayLayer::BitsPerBlock,
            OverlayLayer::TransformType,
            OverlayLayer::Skip,
            OverlayLayer::SegmentId,
            OverlayLayer::FilmGrain,
        ]
    }

    pub fn name(&self) -> &'static str {
        match self {
            OverlayLayer::Grid => "Grid",
            OverlayLayer::BlockPartition => "Block Partition",
            OverlayLayer::PredictionMode => "Prediction Mode",
            OverlayLayer::IntraDirection => "Intra Direction",
            OverlayLayer::MotionVectors => "Motion Vectors",
            OverlayLayer::ReferenceFrames => "Reference Frames",
            OverlayLayer::QpMap => "QP Map",
            OverlayLayer::BitsPerBlock => "Bits/Block",
            OverlayLayer::TransformType => "Transform Type",
            OverlayLayer::Skip => "Skip",
            OverlayLayer::SegmentId => "Segment ID",
            OverlayLayer::FilmGrain => "Film Grain",
        }
    }
}

// ============================================================================
// Syntax Tree Types (Phase 0 - Tri-sync)
// ============================================================================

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

/// Comprehensive test suite with Arrange-Act-Assert pattern
#[allow(
    unused_imports,
    unused_variables,
    unused_mut,
    dead_code,
    unused_comparisons,
    unused_must_use,
    hidden_glob_reexports,
    unreachable_code,
    non_camel_case_types,
    unused_parens,
    unused_assignments
)]
#[cfg(test)]
mod tests {
    include!("types_test.rs");
}
