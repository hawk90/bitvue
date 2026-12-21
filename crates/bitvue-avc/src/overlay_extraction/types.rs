//! Macroblock, motion-vector and macroblock-type data model.

use bitvue_engine::partition_grid::PartitionType;
use serde::{Deserialize, Serialize};

/// Macroblock type for H.264
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MbType {
    /// I macroblock (intra)
    I4x4,
    I16x16,
    IPCM,
    /// P macroblock (predicted)
    PLuma,
    P8x8,
    /// B macroblock (bi-predictive)
    BDirect,
    B16x16,
    B16x8,
    B8x16,
    B8x8,
    /// Skip macroblock
    PSkip,
    BSkip,
}

impl MbType {
    /// Check if this is an INTRA macroblock
    pub fn is_intra(&self) -> bool {
        matches!(self, MbType::I4x4 | MbType::I16x16 | MbType::IPCM)
    }

    /// Check if this is a SKIP macroblock
    pub fn is_skip(&self) -> bool {
        matches!(self, MbType::PSkip | MbType::BSkip)
    }

    /// Get partition type for visualization
    pub fn to_partition_type(self) -> PartitionType {
        match self {
            MbType::I4x4 => PartitionType::Split,
            MbType::I16x16 => PartitionType::None,
            MbType::IPCM => PartitionType::None,
            MbType::PLuma => PartitionType::None,
            MbType::P8x8 => PartitionType::Split,
            MbType::BDirect => PartitionType::None,
            MbType::BSkip | MbType::PSkip => PartitionType::None,
            MbType::B16x16 => PartitionType::None,
            MbType::B16x8 => PartitionType::Horz,
            MbType::B8x16 => PartitionType::Vert,
            MbType::B8x8 => PartitionType::Split,
        }
    }
}

/// One macroblock as the slice-data walk read it. Only macroblocks the walk actually read are
/// ever built: a macroblock the walk did not reach has no `Macroblock` at all (#1130).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Macroblock {
    /// Macroblock address (CurrMbAddr)
    pub mb_addr: u32,
    /// Macroblock position in pixels
    pub x: u32,
    pub y: u32,
    /// Macroblock type (mb_type, or P_Skip / B_Skip)
    pub mb_type: MbType,
    /// Skip flag
    pub skip: bool,
    /// QP_Y (7-37). `None` when the walk did not read the macroblock's mb_qp_delta; the walk
    /// reports a coded macroblock only once it has read all of it, so it has a QP. A skipped macroblock, or
    /// one without mb_qp_delta, has QP_Y,PRED (mb_qp_delta inferred 0, 7.4.5).
    pub qp: Option<i16>,
    /// mvd_l0 of the first macroblock / sub-macroblock partition (7.4.5.1): the coded
    /// difference, not the motion vector, whose predictor (8.4.1.3) is not derived here.
    pub mvd_l0: Option<MotionVector>,
    /// mvd_l1 of the first partition that uses list 1.
    pub mvd_l1: Option<MotionVector>,
    /// ref_idx_l0 of the first partition that uses list 0 (0 for P_Skip, 8.4.1.1, and when the
    /// syntax element is absent because only one reference is active, 7.4.5.1).
    pub ref_idx_l0: Option<i8>,
    /// ref_idx_l1 of the first partition that uses list 1.
    pub ref_idx_l1: Option<i8>,
}

impl Macroblock {
    /// Macroblock `mb_addr` of a picture `pic_width_in_mbs` macroblocks wide, at its pixel
    /// position, with no motion data.
    pub(super) fn at(
        mb_addr: u32,
        pic_width_in_mbs: u32,
        mb_type: MbType,
        skip: bool,
        qp: Option<i16>,
    ) -> Self {
        Self {
            mb_addr,
            x: (mb_addr % pic_width_in_mbs) * 16,
            y: (mb_addr / pic_width_in_mbs) * 16,
            mb_type,
            skip,
            qp,
            mvd_l0: None,
            mvd_l1: None,
            ref_idx_l0: None,
            ref_idx_l1: None,
        }
    }
}

/// Motion vector for H.264 (quarter-pel precision)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MotionVector {
    /// Horizontal component (quarter-pel units)
    pub x: i32,
    /// Vertical component (quarter-pel units)
    pub y: i32,
}

impl MotionVector {
    /// Create new motion vector
    pub fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// Zero motion vector
    pub fn zero() -> Self {
        Self { x: 0, y: 0 }
    }
}
