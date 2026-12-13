//! Core types for bitstream analysis

use serde::{Deserialize, Serialize};

mod syntax;
pub use syntax::{BitRange, SyntaxModel, SyntaxNode, SyntaxNodeId};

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
