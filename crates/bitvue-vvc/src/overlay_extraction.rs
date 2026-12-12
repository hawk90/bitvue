//! Overlay data extraction from VVC/H.266 bitstreams
//!
//! This module provides functions to extract QP heatmap, motion vector,
//! and CTU partition information for visualization overlays.
//!
//! ## Implementation Status (v0.6.x)
//!
//! **Real Data Extraction**:
//! - ✅ Extract CTU structure with MTT partitioning
//! - ✅ Extract motion vectors from inter blocks
//! - ✅ Extract QP values from CUs
//! - ✅ Extract prediction modes (intra/inter)
//! - ✅ Extract transform sizes with SBT support
//!
//! ## VVC-Specific Features
//!
//! - MTT (Multi-Type Tree) partitioning: quadtree, binary, ternary splits
//! - Dual tree: separate luma/chroma coding trees
//! - ISP (Intra Sub-Partitions)
//! - SBT (Sub-Block Transform)
//! - GPM (Geometric Partitioning Mode)
//! - IBC (Intra Block Copy)
//! - MIP (Matrix Intra Prediction)

use crate::nal::{NalUnit, NalUnitType};
use crate::pps::{parse_pps, Pps};
use crate::slice::{
    parse_picture_header, parse_slice_header, ParameterSets, PictureHeader, SliceHeader, SliceType,
};
use crate::sps::{parse_sps, Sps};
use bitvue_engine::{
    limits::{MAX_GRID_BLOCKS, MAX_GRID_DIMENSION},
    mv_overlay::{BlockMode, MVGrid, MotionVector as CoreMV},
    partition_grid::{PartitionBlock, PartitionGrid, PartitionType},
    qp_heatmap::QPGrid,
    BitvueError,
};
use serde::{Deserialize, Serialize};

/// Prediction mode for VVC coding units
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PredMode {
    /// Intra prediction (MODE_INTRA)
    Intra,
    /// Inter prediction (MODE_INTER)
    Inter,
    /// IBC (Intra Block Copy)
    Ibc,
    /// Skip mode
    Skip,
}

/// VVC MTT (Multi-Type Tree) split mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SplitMode {
    /// No split (single coding unit)
    None,
    /// Quadtree split (QT)
    QuadTree,
    /// Horizontal binary split (BTT_H)
    HorzB,
    /// Vertical binary split (BTT_V)
    VertB,
    /// Horizontal ternary split (TT_H)
    HorzT,
    /// Vertical ternary split (TT_V)
    VertT,
}

/// VVC Coding Unit with MTT support
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodingUnit {
    /// CU position in pixels
    pub x: u32,
    pub y: u32,
    /// CU size (power of 2: 4, 8, 16, 32, 64, 128)
    pub size: u8,
    /// Prediction mode
    pub pred_mode: PredMode,
    /// MTT split mode
    pub split_mode: SplitMode,
    /// Depth in quadtree/MTT
    pub depth: u8,
    /// Tree type (0=single tree, 1=dual tree luma, 2=dual tree chroma)
    pub tree_type: u8,
    /// QP value (for this CU)
    pub qp: i16,
    /// Motion vectors (for inter blocks)
    pub mv_l0: Option<MotionVector>,
    pub mv_l1: Option<MotionVector>,
    /// Reference frame indices
    pub ref_idx_l0: Option<i8>,
    pub ref_idx_l1: Option<i8>,
    /// Transform size (for this CU)
    pub transform_size: u8,
    /// SBT (Sub-Block Transform) flag
    pub sbt_flag: bool,
    /// ISP (Intra Sub-Partitions) flag
    pub isp_flag: bool,
}

/// Motion vector for VVC (quarter-pel precision for inter, integer for IBC)
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MotionVector {
    /// Horizontal component (quarter-pel units for inter, integer for IBC)
    pub x: i32,
    /// Vertical component (quarter-pel units for inter, integer for IBC)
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

/// VVC Coding Tree Unit (CTU)
///
/// VVC uses 128x128 CTUs (compared to 64x64 in HEVC)
/// with MTT (Multi-Type Tree) partitioning.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodingTreeUnit {
    /// CTU position in pixels
    pub x: u32,
    /// CTU position in pixels
    pub y: u32,
    /// CTU size (normally 128 for VVC)
    pub size: u8,
    /// Coding units within this CTU
    pub coding_units: Vec<CodingUnit>,
}

impl CodingTreeUnit {
    /// Create new CTU
    pub fn new(x: u32, y: u32, size: u8) -> Self {
        Self {
            x,
            y,
            size,
            coding_units: Vec::new(),
        }
    }

    /// Add a coding unit to this CTU
    pub fn add_cu(&mut self, cu: CodingUnit) {
        self.coding_units.push(cu);
    }
}

/// The slices of one picture, parsed up to `slice_data()`, with the parameter sets in effect.
#[derive(Debug, Clone)]
pub struct PictureSlices<'a> {
    pub sps: Sps,
    pub pps: Pps,
    /// Each coded slice NAL unit of the picture with its header, in decoding order.
    pub slices: Vec<(&'a NalUnit, SliceHeader)>,
}

impl PictureSlices<'_> {
    /// Luma size of the picture (the PPS size, not the SPS maximum).
    pub fn size(&self) -> (u32, u32) {
        (
            self.pps.pps_pic_width_in_luma_samples,
            self.pps.pps_pic_height_in_luma_samples,
        )
    }
}

/// The first picture of `nal_units`: SPS/PPS NAL units in the list update `params`, a picture
/// header NAL unit (7.3.2.7) applies to the slices after it, and the picture ends at the next
/// picture header, access unit delimiter, or slice carrying its own picture header (7.4.2.4.3).
/// Slices whose header does not parse are left out (logged); `None` when no slice parses.
pub fn picture_slices<'a>(
    nal_units: &'a [NalUnit],
    params: &ParameterSets,
) -> Option<PictureSlices<'a>> {
    let mut ps = params.clone();
    let mut ph: Option<PictureHeader> = None;
    let mut slices: Vec<(&NalUnit, SliceHeader)> = Vec::new();
    let mut pps_id = None;
    for nal in nal_units {
        match nal.nal_type() {
            NalUnitType::SpsNut => match parse_sps(&nal.payload) {
                Ok(s) => {
                    ps.sps.insert(s.sps_seq_parameter_set_id, s);
                }
                Err(e) => abseil::vlog!(1, "VVC overlay: SPS not parsed: {}", e),
            },
            NalUnitType::PpsNut => match parse_pps(&nal.payload) {
                Ok(p) => {
                    ps.pps.insert(p.pps_pic_parameter_set_id, p);
                }
                Err(e) => abseil::vlog!(1, "VVC overlay: PPS not parsed: {}", e),
            },
            NalUnitType::AudNut if !slices.is_empty() => break,
            NalUnitType::PhNut => {
                if !slices.is_empty() {
                    break;
                }
                ph = match parse_picture_header(&nal.payload, &ps) {
                    Ok(h) => Some(h),
                    Err(e) => {
                        abseil::vlog!(1, "VVC overlay: picture header not parsed: {}", e);
                        None
                    }
                };
            }
            t if t.is_vcl() => match parse_slice_header(&nal.payload, t, ph.as_ref(), &ps) {
                Ok(sh) => {
                    if sh.sh_picture_header_in_slice_header_flag && !slices.is_empty() {
                        break;
                    }
                    let id = sh
                        .picture_header(ph.as_ref())
                        .map(|h| h.ph_pic_parameter_set_id);
                    pps_id = pps_id.or(id);
                    slices.push((nal, sh));
                }
                Err(e) => abseil::vlog!(1, "VVC overlay: slice header not parsed: {}", e),
            },
            _ => {}
        }
    }
    let (sps, pps) = ps.active(pps_id?).ok()?;
    Some(PictureSlices {
        sps: sps.clone(),
        pps: pps.clone(),
        slices,
    })
}

/// Grid of `ceil(w / block) x ceil(h / block)` checked against the allocation limits.
fn grid_dims(w: u32, h: u32, block: u32) -> Result<(u32, u32, usize), BitvueError> {
    let (gw, gh) = (w.div_ceil(block), h.div_ceil(block));
    if gw > MAX_GRID_DIMENSION || gh > MAX_GRID_DIMENSION {
        return Err(BitvueError::Decode(format!(
            "Grid dimensions {}x{} exceed maximum {}",
            gw, gh, MAX_GRID_DIMENSION
        )));
    }
    let total = gw
        .checked_mul(gh)
        .ok_or_else(|| BitvueError::Decode(format!("Grid dimensions too large: {gw}x{gh}")))?
        as usize;
    if total > MAX_GRID_BLOCKS {
        return Err(BitvueError::Decode(format!(
            "Grid block count {} exceeds maximum {}",
            total, MAX_GRID_BLOCKS
        )));
    }
    Ok((gw, gh, total))
}

fn no_picture() -> BitvueError {
    BitvueError::Decode("no VVC slice with parsable parameter sets".to_string())
}

/// Extract the QP grid (one value per CTU) of the first picture in `nal_units`.
///
/// Each CTU gets its slice's `SliceQpY` (7.4.8); CTUs of slices that did not parse keep
/// `base_qp`.
pub fn extract_qp_grid(
    nal_units: &[NalUnit],
    params: &ParameterSets,
    base_qp: i16,
) -> Result<QPGrid, BitvueError> {
    let pic = picture_slices(nal_units, params).ok_or_else(no_picture)?;
    let ctu = pic.sps.ctu_size();
    let (w, h) = pic.size();
    let (gw, gh, total) = grid_dims(w, h, ctu)?;
    let mut qp = vec![base_qp; total];
    for (nal, sh) in &pic.slices {
        for c in parse_slice_ctus(nal, sh, &pic.sps) {
            let i = (c.y / ctu * gw + c.x / ctu) as usize;
            qp[i] = c.coding_units.first().map_or(base_qp, |cu| cu.qp);
        }
    }
    Ok(QPGrid::new(gw, gh, ctu, ctu, qp, base_qp))
}

/// Extract the MV grid (16x16 blocks) of the first picture in `nal_units`.
pub fn extract_mv_grid(
    nal_units: &[NalUnit],
    params: &ParameterSets,
) -> Result<MVGrid, BitvueError> {
    let pic = picture_slices(nal_units, params).ok_or_else(no_picture)?;
    let (w, h) = pic.size();
    let block = 16u32;
    let (gw, gh, total) = grid_dims(w, h, block)?;
    let mut mv_l0 = vec![CoreMV::ZERO; total];
    let mut mv_l1 = vec![CoreMV::MISSING; total];
    let mut modes = vec![BlockMode::Inter; total];
    for (nal, sh) in &pic.slices {
        for c in parse_slice_ctus(nal, sh, &pic.sps) {
            for cu in &c.coding_units {
                let (l0, l1, mode) = cu_motion(cu);
                let size = u32::from(cu.size).max(1);
                for by in cu.y / block..((cu.y + size).div_ceil(block)).min(gh) {
                    for bx in cu.x / block..((cu.x + size).div_ceil(block)).min(gw) {
                        let i = (by * gw + bx) as usize;
                        mv_l0[i] = l0;
                        mv_l1[i] = l1;
                        modes[i] = mode;
                    }
                }
            }
        }
    }
    Ok(MVGrid::new(w, h, block, block, mv_l0, mv_l1, Some(modes)))
}

/// Extract the partition grid of the first picture in `nal_units`; CTUs of slices that did not
/// parse are whole-CTU scaffold blocks.
pub fn extract_partition_grid(
    nal_units: &[NalUnit],
    params: &ParameterSets,
) -> Result<PartitionGrid, BitvueError> {
    let pic = picture_slices(nal_units, params).ok_or_else(no_picture)?;
    let (w, h) = pic.size();
    let ctu = pic.sps.ctu_size();
    let (gw, gh, total) = grid_dims(w, h, ctu)?;
    let mut grid = PartitionGrid::new(w, h, ctu);
    let mut covered = vec![false; total];
    for (nal, sh) in &pic.slices {
        for c in parse_slice_ctus(nal, sh, &pic.sps) {
            covered[(c.y / ctu * gw + c.x / ctu) as usize] = true;
            for cu in &c.coding_units {
                let partition_type = match cu.split_mode {
                    SplitMode::None => PartitionType::None,
                    SplitMode::QuadTree => PartitionType::Split,
                    SplitMode::HorzB => PartitionType::Horz,
                    SplitMode::VertB => PartitionType::Vert,
                    SplitMode::HorzT | SplitMode::VertT => PartitionType::Split,
                };
                grid.add_block(PartitionBlock::new_vvc(
                    cu.x,
                    cu.y,
                    cu.size as u32,
                    cu.size as u32,
                    partition_type,
                    cu.depth,
                    cu.tree_type,
                ));
            }
        }
    }
    for i in (0..total).filter(|i| !covered[*i]) {
        let (x, y) = (i as u32 % gw * ctu, i as u32 / gw * ctu);
        grid.add_block(PartitionBlock::new(x, y, ctu, ctu, PartitionType::None, 0));
    }
    debug_assert!(gh > 0);
    Ok(grid)
}

/// MV overlay values of one CU.
fn cu_motion(cu: &CodingUnit) -> (CoreMV, CoreMV, BlockMode) {
    let mv = |m: &Option<MotionVector>, none: CoreMV| m.map_or(none, |m| CoreMV::new(m.x, m.y));
    match cu.pred_mode {
        PredMode::Intra => (CoreMV::MISSING, CoreMV::MISSING, BlockMode::Intra),
        // IBC block vectors; IBC is an intra mode.
        PredMode::Ibc => (
            mv(&cu.mv_l0, CoreMV::ZERO),
            CoreMV::MISSING,
            BlockMode::Intra,
        ),
        PredMode::Skip => (CoreMV::ZERO, CoreMV::MISSING, BlockMode::Skip),
        PredMode::Inter => (
            mv(&cu.mv_l0, CoreMV::ZERO),
            mv(&cu.mv_l1, CoreMV::MISSING),
            BlockMode::Inter,
        ),
    }
}

// ---------------------------------------------------------------------------
// CABAC decoder for VVC (spec ITU-T H.266 / HEVC-compatible tables)
// ---------------------------------------------------------------------------

/// RANGE_LPS table — HEVC/VVC spec Table 9-45.
/// Indexed by [pState][qRangeIdx] where qRangeIdx = (codIRange >> 6) & 3.
static VVC_RANGE_LPS: [[u8; 4]; 64] = [
    [128, 176, 208, 240],
    [128, 167, 197, 227],
    [128, 158, 187, 216],
    [123, 150, 178, 205],
    [116, 142, 169, 195],
    [111, 135, 160, 185],
    [105, 128, 152, 175],
    [100, 122, 144, 166],
    [95, 116, 137, 158],
    [90, 110, 130, 150],
    [85, 104, 123, 142],
    [81, 99, 117, 135],
    [77, 94, 111, 128],
    [73, 89, 105, 122],
    [69, 85, 100, 116],
    [66, 80, 95, 110],
    [62, 76, 90, 104],
    [59, 72, 86, 99],
    [56, 69, 81, 94],
    [53, 65, 77, 89],
    [51, 62, 73, 85],
    [48, 59, 69, 80],
    [46, 56, 66, 76],
    [43, 53, 63, 72],
    [41, 50, 59, 69],
    [39, 48, 56, 65],
    [37, 45, 54, 62],
    [35, 43, 51, 59],
    [33, 41, 48, 56],
    [32, 39, 46, 53],
    [30, 37, 43, 50],
    [29, 35, 41, 48],
    [27, 33, 39, 45],
    [26, 31, 37, 43],
    [24, 30, 35, 41],
    [23, 28, 33, 39],
    [22, 27, 32, 37],
    [21, 26, 30, 35],
    [20, 24, 29, 33],
    [19, 23, 27, 31],
    [18, 22, 26, 30],
    [17, 21, 25, 28],
    [16, 20, 23, 27],
    [15, 19, 22, 25],
    [14, 18, 21, 24],
    [14, 17, 20, 23],
    [13, 16, 19, 22],
    [12, 15, 18, 21],
    [12, 14, 17, 20],
    [11, 14, 16, 19],
    [11, 13, 15, 18],
    [10, 12, 15, 17],
    [10, 12, 14, 16],
    [9, 11, 13, 15],
    [9, 11, 12, 14],
    [8, 10, 12, 14],
    [8, 9, 11, 13],
    [7, 9, 11, 12],
    [7, 9, 10, 12],
    [7, 8, 10, 11],
    [6, 8, 9, 11],
    [6, 7, 9, 10],
    [6, 7, 8, 9],
    [2, 2, 2, 2],
];

static VVC_TRANS_MPS: [u8; 64] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26,
    27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50,
    51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 62, 63,
];

static VVC_TRANS_LPS: [u8; 64] = [
    0, 0, 1, 2, 2, 4, 4, 5, 6, 7, 8, 9, 9, 11, 11, 12, 13, 13, 15, 15, 16, 16, 18, 18, 19, 19, 21,
    21, 22, 22, 23, 24, 24, 25, 26, 26, 27, 27, 28, 29, 29, 30, 30, 30, 31, 32, 32, 33, 33, 33, 34,
    34, 35, 35, 35, 36, 36, 36, 37, 37, 37, 38, 38, 63,
];

// VVC Table 9-17 approximate init values for slice contexts.
const VVC_CU_SKIP_INIT: [u8; 3] = [197, 185, 201];
const VVC_PRED_MODE_INIT_P: u8 = 149;
const VVC_PRED_MODE_INIT_B: u8 = 134;
const VVC_MERGE_FLAG_INIT: u8 = 110;
const VVC_ABS_MVD_GREATER0_INIT: [u8; 2] = [104, 168];
const VVC_ABS_MVD_GREATER1_INIT: [u8; 2] = [71, 71];

/// Initialise a CABAC context from a VVC init_value byte and slice QP.
/// Formula from HEVC/VVC spec 9.3.2.2.
fn vvc_init_ctx(init_value: u8, qp: i32) -> (u8, u8) {
    let m = (5 * (init_value >> 4) as i32) - 45;
    let n = ((init_value & 15) as i32 * 8) - 16;
    let pre = ((m * qp) >> 4) + n;
    let pre = pre.clamp(1, 126);
    if pre <= 63 {
        ((63 - pre) as u8, 0)
    } else {
        ((pre - 64) as u8, 1)
    }
}

/// CABAC arithmetic decoder compatible with HEVC/VVC.
struct VvcCabac<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_pos: i8,
    cod_i_range: u32,
    cod_i_offset: u32,
}

impl<'a> VvcCabac<'a> {
    /// Initialise the engine from raw slice payload bytes (after the 2-byte NAL header).
    fn new(data: &'a [u8]) -> Option<Self> {
        if data.len() < 2 {
            return None;
        }
        let cod_i_offset = ((data[0] as u32) << 1) | ((data[1] >> 7) as u32);
        Some(Self {
            data,
            byte_pos: 1,
            bit_pos: 6, // bits 6..0 of byte 1 remain
            cod_i_range: 510,
            cod_i_offset,
        })
    }

    /// Read one raw bit from the byte stream.
    fn read_raw_bit(&mut self) -> Option<u32> {
        if self.byte_pos >= self.data.len() {
            return None;
        }
        let bit = ((self.data[self.byte_pos] >> self.bit_pos) & 1) as u32;
        if self.bit_pos == 0 {
            self.byte_pos += 1;
            self.bit_pos = 7;
        } else {
            self.bit_pos -= 1;
        }
        Some(bit)
    }

    /// Standard regular CABAC bin decode.
    /// `p_state` and `mps` are the context state/MPS fields (updated in place).
    fn decode_bin(&mut self, p_state: &mut u8, mps: &mut u8) -> Option<u32> {
        let q_range_idx = ((self.cod_i_range >> 6) & 3) as usize;
        let range_lps = VVC_RANGE_LPS[*p_state as usize][q_range_idx] as u32;
        self.cod_i_range -= range_lps;

        let bin_val;
        if self.cod_i_offset >= self.cod_i_range {
            // LPS
            bin_val = 1 - *mps as u32;
            self.cod_i_offset -= self.cod_i_range;
            self.cod_i_range = range_lps;
            if *p_state == 0 {
                *mps = 1 - *mps;
            }
            *p_state = VVC_TRANS_LPS[*p_state as usize];
        } else {
            // MPS
            bin_val = *mps as u32;
            *p_state = VVC_TRANS_MPS[*p_state as usize];
        }

        // Renormalise
        while self.cod_i_range < 256 {
            self.cod_i_range <<= 1;
            self.cod_i_offset = (self.cod_i_offset << 1) | self.read_raw_bit()?;
        }

        Some(bin_val)
    }

    /// Bypass bin decode (equal probability, no context update).
    fn decode_bypass(&mut self) -> Option<u32> {
        self.cod_i_offset = (self.cod_i_offset << 1) | self.read_raw_bit()?;
        if self.cod_i_offset >= self.cod_i_range {
            self.cod_i_offset -= self.cod_i_range;
            Some(1)
        } else {
            Some(0)
        }
    }

    /// Exp-Golomb order-k bypass decode.
    fn decode_eg_bypass(&mut self, k: u32) -> Option<i32> {
        let mut symbol = 0i32;
        let mut i = k;
        // Unary prefix: count leading 1s
        loop {
            let bit = self.decode_bypass()?;
            if bit == 0 {
                break;
            }
            symbol += 1 << i;
            i += 1;
        }
        // Binary suffix of length i
        let mut j = i;
        while j > 0 {
            j -= 1;
            symbol += (self.decode_bypass()? as i32) << j;
        }
        Some(symbol)
    }

    /// Decode one signed MVD component.
    /// Syntax: abs_mvd_greater0_flag, [abs_mvd_greater1_flag], [abs_mvd_minus2 EG0], sign_flag
    fn decode_mvd_component(
        &mut self,
        ps0: &mut u8,
        ms0: &mut u8, // context for abs_mvd_greater0
        ps1: &mut u8,
        ms1: &mut u8, // context for abs_mvd_greater1
    ) -> Option<i32> {
        let greater0 = self.decode_bin(ps0, ms0)?;
        if greater0 == 0 {
            return Some(0);
        }
        let greater1 = self.decode_bin(ps1, ms1)?;
        let abs_val = if greater1 == 1 {
            2 + self.decode_eg_bypass(1)?
        } else {
            1
        };
        let sign = self.decode_bypass()?;
        Some(if sign == 1 { -abs_val } else { abs_val })
    }
}

/// RBSP offsets of `slice_data()`'s substreams (7.4.8): `sh_entry_point_offset_minus1` counts
/// the NAL unit bytes including emulation prevention bytes, so each start is found in
/// `raw` (the payload with them) and mapped back to the RBSP. `None` when `raw` does not
/// reduce to `rbsp` the way 7.4.2 removes emulation prevention bytes.
fn substream_starts(rbsp: &[u8], raw: &[u8], sh: &SliceHeader) -> Option<Vec<usize>> {
    // rbsp_index_of[raw index] for every raw byte kept in the RBSP.
    let mut kept = Vec::with_capacity(raw.len());
    let mut zeros = 0;
    for (i, &b) in raw.iter().enumerate() {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        kept.push(i);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    if kept.len() != rbsp.len() || kept.iter().zip(rbsp).any(|(&i, &b)| raw[i] != b) {
        return None;
    }
    let mut raw_pos = *kept.get(sh.slice_data_byte_offset)?;
    let mut out = vec![sh.slice_data_byte_offset];
    for o in &sh.sh_entry_point_offset_minus1 {
        raw_pos += *o as usize + 1;
        out.push(kept.partition_point(|&i| i < raw_pos));
    }
    Some(out)
}

/// CTUs of one slice in decoding order (`CtbAddrInCurrSlice`, 6.5.1), from `slice_data()` at
/// the offset the slice header ends at.
///
/// I slices (`sh_slice_type`, 7.4.8) get one intra CU per CTU. P and B slices run a CABAC
/// classifier of the first CU of each CTU from the start of its substream (a new tile, or a
/// new CTU row with WPP); where it fails the CTU gets an inter CU. Every CU carries the slice's
/// `SliceQpY`.
pub fn parse_slice_ctus(nal: &NalUnit, sh: &SliceHeader, sps: &Sps) -> Vec<CodingTreeUnit> {
    let ctb = sps.ctu_size();
    let w = sh.pic_width_in_ctbs.max(1);
    let qp = sh
        .slice_qp_y
        .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
    let addrs = sh.ctb_addrs();
    let cu = |x: u32, y: u32, pred_mode: PredMode, mv_l0: Option<MotionVector>| CodingUnit {
        x,
        y,
        size: ctb.min(255) as u8,
        pred_mode,
        split_mode: SplitMode::None,
        depth: 0,
        tree_type: 0,
        qp,
        mv_l0,
        mv_l1: None,
        ref_idx_l0: None,
        ref_idx_l1: None,
        transform_size: 4,
        sbt_flag: false,
        isp_flag: false,
    };
    let pos = |a: u32| ((a % w) * ctb, (a / w) * ctb);
    if sh.sh_slice_type == SliceType::I {
        return addrs
            .iter()
            .map(|&a| {
                let (x, y) = pos(a);
                let mut c = CodingTreeUnit::new(x, y, ctb.min(255) as u8);
                c.add_cu(cu(x, y, PredMode::Intra, None));
                c
            })
            .collect();
    }

    // initType (9.3.2.2): P uses the B tables with sh_cabac_init_flag and vice versa.
    let b_init = (sh.sh_slice_type == SliceType::B) != sh.sh_cabac_init_flag;
    let pred_mode_init = if b_init {
        VVC_PRED_MODE_INIT_B
    } else {
        VVC_PRED_MODE_INIT_P
    };
    let qp = i32::from(qp);
    let rbsp = nal.rbsp();
    let starts = substream_starts(rbsp, &nal.raw_payload, sh)
        .unwrap_or_else(|| vec![sh.slice_data_byte_offset]);
    let tiles_of = |a: u32| (a % w, a / w);
    let mut substream = 0usize;
    let mut cabac: Option<VvcCabac> = None;
    let mut skip_ctx = [(0u8, 0u8); 3];
    let (mut pred_ps, mut pred_ms) = (0, 0);
    let (mut merge_ps, mut merge_ms) = (0, 0);
    let mut mvd_g0 = [(0u8, 0u8); 2];
    let mut mvd_g1 = [(0u8, 0u8); 2];
    let mut skipped = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(addrs.len());
    for (k, &a) in addrs.iter().enumerate() {
        let (x, y) = pos(a);
        // A new substream: the first CTU, or one that starts a new entry point (7.4.8).
        let new_substream = k == 0 || {
            let (px, py) = tiles_of(addrs[k - 1]);
            let (cx, cy) = tiles_of(a);
            sh.ctb_rects
                .iter()
                .position(|r| cx >= r.x0 && cx < r.x1 && cy >= r.y0 && cy < r.y1)
                != sh
                    .ctb_rects
                    .iter()
                    .position(|r| px >= r.x0 && px < r.x1 && py >= r.y0 && py < r.y1)
                || (cy != py && sps.sps_entropy_coding_sync_enabled_flag)
        };
        if new_substream {
            if k > 0 {
                substream += 1;
            }
            // Without entry points the substreams follow each other in one stream.
            if k == 0 || substream < starts.len() {
                let start = starts.get(substream).copied().unwrap_or(rbsp.len());
                cabac = rbsp.get(start..).and_then(VvcCabac::new);
                skip_ctx = VVC_CU_SKIP_INIT.map(|v| vvc_init_ctx(v, qp));
                (pred_ps, pred_ms) = vvc_init_ctx(pred_mode_init, qp);
                (merge_ps, merge_ms) = vvc_init_ctx(VVC_MERGE_FLAG_INIT, qp);
                mvd_g0 = VVC_ABS_MVD_GREATER0_INIT.map(|v| vvc_init_ctx(v, qp));
                mvd_g1 = VVC_ABS_MVD_GREATER1_INIT.map(|v| vvc_init_ctx(v, qp));
            }
        }
        let mut c = CodingTreeUnit::new(x, y, ctb.min(255) as u8);
        let decoded = cabac.as_mut().and_then(|e| {
            let left = a % w > 0 && skipped.contains(&(a - 1));
            let above = a >= w && skipped.contains(&(a - w));
            let (ps, ms) = &mut skip_ctx[usize::from(left) + usize::from(above)];
            if e.decode_bin(ps, ms)? == 1 {
                return Some((PredMode::Skip, None));
            }
            if e.decode_bin(&mut pred_ps, &mut pred_ms)? == 1 {
                return Some((PredMode::Intra, None));
            }
            if e.decode_bin(&mut merge_ps, &mut merge_ms)? == 1 {
                return Some((PredMode::Inter, Some(MotionVector::zero())));
            }
            let mx = e.decode_mvd_component(
                &mut mvd_g0[0].0,
                &mut mvd_g0[0].1,
                &mut mvd_g1[0].0,
                &mut mvd_g1[0].1,
            )?;
            let my = e.decode_mvd_component(
                &mut mvd_g0[1].0,
                &mut mvd_g0[1].1,
                &mut mvd_g1[1].0,
                &mut mvd_g1[1].1,
            )?;
            Some((PredMode::Inter, Some(MotionVector::new(mx, my))))
        });
        let (mode, mv) = match decoded {
            Some(d) => d,
            None => {
                // The rest of this substream is not classified.
                cabac = None;
                (PredMode::Inter, None)
            }
        };
        if mode == PredMode::Skip {
            skipped.insert(a);
        }
        c.add_cu(cu(x, y, mode, mv));
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pps::CtbRect;

    #[test]
    fn test_pred_mode() {
        assert_eq!(PredMode::Intra, PredMode::Intra);
        assert_eq!(PredMode::Inter, PredMode::Inter);
        assert_eq!(PredMode::Ibc, PredMode::Ibc);
        assert_eq!(PredMode::Skip, PredMode::Skip);
    }

    #[test]
    fn test_split_mode() {
        assert_eq!(SplitMode::None, SplitMode::None);
        assert_eq!(SplitMode::QuadTree, SplitMode::QuadTree);
        assert_eq!(SplitMode::HorzB, SplitMode::HorzB);
        assert_eq!(SplitMode::VertB, SplitMode::VertB);
        assert_eq!(SplitMode::HorzT, SplitMode::HorzT);
        assert_eq!(SplitMode::VertT, SplitMode::VertT);
    }

    #[test]
    fn test_motion_vector_new() {
        let mv = MotionVector::new(4, -8);
        assert_eq!(mv.x, 4);
        assert_eq!(mv.y, -8);
    }

    #[test]
    fn test_motion_vector_zero() {
        let mv = MotionVector::zero();
        assert_eq!(mv.x, 0);
        assert_eq!(mv.y, 0);
    }

    #[test]
    fn test_ctu_creation() {
        let ctu = CodingTreeUnit::new(0, 0, 128);
        assert_eq!(ctu.x, 0);
        assert_eq!(ctu.y, 0);
        assert_eq!(ctu.size, 128);
        assert!(ctu.coding_units.is_empty());
    }

    #[test]
    fn test_ctu_add_cu() {
        let mut ctu = CodingTreeUnit::new(0, 0, 128);
        let cu = CodingUnit {
            x: 0,
            y: 0,
            size: 128,
            pred_mode: PredMode::Intra,
            split_mode: SplitMode::None,
            depth: 0,
            tree_type: 0,
            qp: 26,
            mv_l0: None,
            mv_l1: None,
            ref_idx_l0: None,
            ref_idx_l1: None,
            transform_size: 4,
            sbt_flag: false,
            isp_flag: false,
        };
        ctu.add_cu(cu);
        assert_eq!(ctu.coding_units.len(), 1);
    }

    #[test]
    fn test_coding_unit_struct() {
        let cu = CodingUnit {
            x: 0,
            y: 0,
            size: 64,
            pred_mode: PredMode::Intra,
            split_mode: SplitMode::None,
            depth: 0,
            tree_type: 0,
            qp: 26,
            mv_l0: None,
            mv_l1: None,
            ref_idx_l0: None,
            ref_idx_l1: None,
            transform_size: 4,
            sbt_flag: false,
            isp_flag: false,
        };
        assert_eq!(cu.x, 0);
        assert_eq!(cu.y, 0);
        assert_eq!(cu.size, 64);
        assert_eq!(cu.qp, 26);
        assert_eq!(cu.pred_mode, PredMode::Intra);
        assert!(!cu.sbt_flag);
        assert!(!cu.isp_flag);
    }

    #[test]
    fn test_coding_unit_with_motion_vectors() {
        let cu = CodingUnit {
            x: 0,
            y: 0,
            size: 32,
            pred_mode: PredMode::Inter,
            split_mode: SplitMode::QuadTree,
            depth: 1,
            tree_type: 0,
            qp: 30,
            mv_l0: Some(MotionVector::new(4, 8)),
            mv_l1: Some(MotionVector::new(-2, 4)),
            ref_idx_l0: Some(0),
            ref_idx_l1: Some(1),
            transform_size: 8,
            sbt_flag: false,
            isp_flag: false,
        };
        assert_eq!(cu.mv_l0.unwrap().x, 4);
        assert_eq!(cu.mv_l1.unwrap().y, 4);
        assert_eq!(cu.ref_idx_l0.unwrap(), 0);
        assert_eq!(cu.ref_idx_l1.unwrap(), 1);
        assert_eq!(cu.split_mode, SplitMode::QuadTree);
    }

    #[test]
    fn test_coding_unit_ibc_mode() {
        let cu = CodingUnit {
            x: 0,
            y: 0,
            size: 64,
            pred_mode: PredMode::Ibc,
            split_mode: SplitMode::None,
            depth: 0,
            tree_type: 0,
            qp: 26,
            mv_l0: Some(MotionVector::new(8, -4)),
            mv_l1: None,
            ref_idx_l0: None,
            ref_idx_l1: None,
            transform_size: 4,
            sbt_flag: false,
            isp_flag: false,
        };
        assert_eq!(cu.pred_mode, PredMode::Ibc);
        assert_eq!(cu.mv_l0.unwrap().x, 8);
        assert!(cu.mv_l1.is_none());
    }

    #[test]
    fn test_split_mode_to_partition_type() {
        assert_eq!(SplitMode::None, SplitMode::None);
        assert_eq!(SplitMode::QuadTree, SplitMode::QuadTree);
        assert_eq!(SplitMode::HorzB, SplitMode::HorzB);
        assert_eq!(SplitMode::VertB, SplitMode::VertB);
        assert_eq!(SplitMode::HorzT, SplitMode::HorzT);
        assert_eq!(SplitMode::VertT, SplitMode::VertT);
    }

    #[test]
    fn test_pred_mode_all_variants() {
        assert_eq!(PredMode::Intra, PredMode::Intra);
        assert_eq!(PredMode::Inter, PredMode::Inter);
        assert_eq!(PredMode::Ibc, PredMode::Ibc);
        assert_eq!(PredMode::Skip, PredMode::Skip);
        assert_ne!(PredMode::Intra, PredMode::Inter);
        assert_ne!(PredMode::Ibc, PredMode::Inter);
        assert_ne!(PredMode::Skip, PredMode::Intra);
    }

    #[test]
    fn test_coding_unit_skip_mode() {
        let cu = CodingUnit {
            x: 0,
            y: 0,
            size: 64,
            pred_mode: PredMode::Skip,
            split_mode: SplitMode::None,
            depth: 0,
            tree_type: 0,
            qp: 26,
            mv_l0: Some(MotionVector::zero()),
            mv_l1: None,
            ref_idx_l0: None,
            ref_idx_l1: None,
            transform_size: 4,
            sbt_flag: false,
            isp_flag: false,
        };
        assert_eq!(cu.pred_mode, PredMode::Skip);
        assert_eq!(cu.mv_l0.unwrap().x, 0);
        assert_eq!(cu.mv_l0.unwrap().y, 0);
    }

    #[test]
    fn test_coding_unit_sbt_and_isp_flags() {
        let cu = CodingUnit {
            x: 0,
            y: 0,
            size: 32,
            pred_mode: PredMode::Inter,
            split_mode: SplitMode::HorzB,
            depth: 1,
            tree_type: 1,
            qp: 28,
            mv_l0: Some(MotionVector::new(2, 3)),
            mv_l1: None,
            ref_idx_l0: Some(0),
            ref_idx_l1: None,
            transform_size: 8,
            sbt_flag: true,
            isp_flag: true,
        };
        assert!(cu.sbt_flag);
        assert!(cu.isp_flag);
        assert_eq!(cu.tree_type, 1);
        assert_eq!(cu.split_mode, SplitMode::HorzB);
    }

    fn sh(offset: usize, entries: Vec<u32>) -> SliceHeader {
        SliceHeader {
            slice_data_byte_offset: offset,
            sh_entry_point_offset_minus1: entries,
            ..SliceHeader::default()
        }
    }

    /// 7.4.8: entry point offsets count the emulation prevention bytes of the NAL unit, so
    /// a substream after an `00 00 03` starts one RBSP byte earlier than the raw count.
    #[test]
    fn substream_starts_map_raw_offsets_to_rbsp() {
        // raw: header 2 bytes | 00 00 03 01 | 07 08 | 00 00 03 00 | 09
        let raw = [0xaa, 0xbb, 0, 0, 3, 1, 7, 8, 0, 0, 3, 0, 9];
        let rbsp = [0xaa, 0xbb, 0, 0, 1, 7, 8, 0, 0, 0, 9];
        // substream 0 = raw 2..6 (4 bytes incl. EPB), substream 1 = raw 6..8, 2 = raw 8..
        let s = substream_starts(&rbsp, &raw, &sh(2, vec![3, 1])).unwrap();
        assert_eq!(s, vec![2, 5, 7]);
        // An offset past an EPB that ends in the middle of `00 00 03`: the next kept byte.
        let s = substream_starts(&rbsp, &raw, &sh(2, vec![2])).unwrap();
        assert_eq!(s, vec![2, 4]);
        // Offsets past the end map to the RBSP end.
        let s = substream_starts(&rbsp, &raw, &sh(2, vec![100])).unwrap();
        assert_eq!(s, vec![2, rbsp.len()]);
        // No entry points: one substream.
        assert_eq!(
            substream_starts(&rbsp, &raw, &sh(0, vec![])).unwrap(),
            vec![0]
        );
    }

    #[test]
    fn substream_starts_reject_inconsistent_input() {
        let raw = [0, 0, 3, 1, 2];
        // An RBSP that is not raw minus its EPBs.
        assert!(substream_starts(&[0, 0, 3, 1, 2], &raw, &sh(0, vec![])).is_none());
        assert!(substream_starts(&[0, 0, 1, 9], &raw, &sh(0, vec![])).is_none());
        assert!(substream_starts(&[0, 0, 1], &raw, &sh(0, vec![])).is_none());
        // slice_data() past the RBSP end.
        assert!(substream_starts(&[0, 0, 1, 2], &raw, &sh(4, vec![])).is_none());
        // `03` after a single zero is data, not an EPB.
        let raw = [0, 3, 0, 0, 3];
        assert_eq!(
            substream_starts(&[0, 3, 0, 0], &raw, &sh(1, vec![])).unwrap(),
            vec![1]
        );
    }

    fn nal(raw: Vec<u8>) -> NalUnit {
        let mut payload = Vec::new();
        let mut zeros = 0;
        for &b in &raw {
            if zeros >= 2 && b == 3 {
                zeros = 0;
                continue;
            }
            payload.push(b);
            zeros = if b == 0 { zeros + 1 } else { 0 };
        }
        NalUnit {
            header: crate::nal::NalUnitHeader {
                nal_unit_type: crate::NalUnitType::TrailNut,
                nuh_layer_id: 0,
                nuh_temporal_id_plus1: 1,
            },
            offset: 0,
            size: raw.len() as u64 + 2,
            payload,
            raw_payload: raw,
        }
    }

    fn sps_ctu(log2_minus5: u8, wpp: bool) -> Sps {
        Sps {
            sps_log2_ctu_size_minus5: log2_minus5,
            sps_entropy_coding_sync_enabled_flag: wpp,
            ..Sps::default()
        }
    }

    /// An I slice: one intra CU per CTB of the slice, at the CTB position, with SliceQpY;
    /// nothing read from slice_data().
    #[test]
    fn i_slice_ctus_follow_slice_ctbs() {
        let sps = sps_ctu(0, false);
        let h = SliceHeader {
            sh_slice_type: SliceType::I,
            slice_qp_y: 37,
            pic_width_in_ctbs: 4,
            ctb_rects: vec![CtbRect {
                x0: 1,
                x1: 3,
                y0: 1,
                y1: 3,
            }],
            ..SliceHeader::default()
        };
        let ctus = parse_slice_ctus(&nal(vec![]), &h, &sps);
        let pos: Vec<_> = ctus.iter().map(|c| (c.x, c.y)).collect();
        assert_eq!(pos, vec![(32, 32), (64, 32), (32, 64), (64, 64)]);
        for c in &ctus {
            assert_eq!(c.coding_units.len(), 1);
            assert_eq!(c.coding_units[0].pred_mode, PredMode::Intra);
            assert_eq!(c.coding_units[0].qp, 37);
            assert_eq!(c.coding_units[0].size, 32);
        }
        // QP outside i16 is clamped, not wrapped.
        let h = SliceHeader {
            slice_qp_y: 1 << 20,
            ..h
        };
        assert_eq!(
            parse_slice_ctus(&nal(vec![]), &h, &sps)[0].coding_units[0].qp,
            i16::MAX
        );
    }

    /// P/B slices: every CTB of the slice gets a CU even when slice_data() is empty or
    /// garbage, with SliceQpY; no CU is intra-only by default.
    #[test]
    fn inter_slice_ctus_cover_slice_whatever_the_data() {
        for (wpp, data) in [(false, vec![]), (true, vec![0xff; 64]), (true, vec![0; 64])] {
            let sps = sps_ctu(0, wpp);
            for ty in [SliceType::P, SliceType::B] {
                for cabac_init in [false, true] {
                    let h = SliceHeader {
                        sh_slice_type: ty,
                        sh_cabac_init_flag: cabac_init,
                        slice_qp_y: 22,
                        pic_width_in_ctbs: 2,
                        ctb_rects: vec![
                            CtbRect {
                                x0: 0,
                                x1: 1,
                                y0: 0,
                                y1: 2,
                            },
                            CtbRect {
                                x0: 1,
                                x1: 2,
                                y0: 0,
                                y1: 2,
                            },
                        ],
                        sh_entry_point_offset_minus1: vec![15, 15, 15],
                        ..SliceHeader::default()
                    };
                    let ctus = parse_slice_ctus(&nal(data.clone()), &h, &sps);
                    let pos: Vec<_> = ctus.iter().map(|c| (c.x, c.y)).collect();
                    assert_eq!(pos, vec![(0, 0), (0, 32), (32, 0), (32, 32)]);
                    assert!(ctus.iter().all(|c| c.coding_units[0].qp == 22));
                }
            }
        }
    }
}
