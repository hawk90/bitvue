//! Overlay data extraction from HEVC/H.265 bitstreams
//!
//! This module provides functions to extract QP heatmap, motion vector,
//! and CTU partition information for visualization overlays.
//!
//! Only what the CABAC scan of the slice data ([`crate::ctu_scan`]) actually read is reported
//! (#1130): the coding units of P and B slice segments up to and including the first one that
//! is not skipped (its pred_mode_flag). A CTU the scan did not reach has no decoded value in any
//! grid; nothing is filled in with a base QP, zero motion, "Inter" or a CTU-sized 2Nx2N block.
//! [`frame_provenance`] says how much of the picture was read.
//!
//! Two values are inferred from the slice segment header for CTUs that were not scanned, by
//! rules of the spec (each cited where it is made), and only when the CTU's slice is known (the
//! CTUs from its slice_segment_address to the next segment's, no tiles, every segment header of
//! the picture parsed):
//!
//! - the prediction mode of every CTU of an I slice is Intra (7.4.9.5: CuPredMode is MODE_INTRA
//!   when slice_type is I);
//! - QpY of every coding unit is SliceQpY when cu_qp_delta_enabled_flag is 0 (7.4.9.14: no
//!   cu_qp_delta, CuQpDeltaVal 0; 8.6.1: qPY_PRED is SliceQpY at the start of the slice and
//!   every QpY equals it).
//!
//! ## Data Flow
//!
//! 1. **NAL Units** → parse_nal_units() → Vec<NalUnit>
//! 2. **Slice Data** → [`crate::ctu_scan::scan_slice_cus`] → coding units by CTU + DecodeOutcome
//! 3. **CTUs** → extract_*_grid() → overlay grids

use crate::ctu_scan::{scan_slice_cus, ScannedCu};
use crate::nal::NalUnit;
use crate::pps::Pps;
use crate::slice::{SliceHeader, SliceType};
use crate::sps::Sps;
pub use bitvue_engine::decode_provenance::{DecodeOutcome, Provenance};
use bitvue_engine::limits::MAX_GRID_BLOCKS;
use bitvue_engine::{
    mv_overlay::{BlockMode, MVGrid, MotionVector as CoreMV},
    partition_grid::{PartitionBlock, PartitionGrid, PartitionType},
    qp_heatmap::{QPGrid, QP_MISSING},
    BitvueError,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Prediction mode for HEVC coding units
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PredMode {
    /// Intra prediction
    Intra,
    /// Inter prediction
    Inter,
    /// Skip mode
    Skip,
}

/// HEVC Part mode for CTU splitting
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartMode {
    /// 2Nx2N (no split)
    Part2Nx2N,
    /// NxN (quadtree split)
    NxN,
    /// 2NxN (horizontal split)
    Part2NxN,
    /// Nx2N (vertical split)
    PartNx2N,
    /// 2NxnU (horizontal asymmetric, upper)
    Part2NxnU,
    /// 2NxnD (horizontal asymmetric, lower)
    Part2NxnD,
    /// nLx2N (vertical asymmetric, left)
    PartnLx2N,
    /// nRx2N (vertical asymmetric, right)
    PartnRx2N,
}

/// HEVC Intra prediction mode
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntraMode {
    /// Planar prediction
    Planar,
    /// DC prediction
    Dc,
    /// Angular mode (0-32)
    Angular(u8),
}

/// One HEVC coding unit as the scan read it. Only coding units the scan actually read are
/// built; a field the scan does not read is `None`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodingUnit {
    /// CU position in pixels
    pub x: u32,
    pub y: u32,
    /// CU size (power of 2: 8, 16, 32, 64)
    pub size: u8,
    /// Prediction mode: Skip (cu_skip_flag 1), or Intra / Inter by pred_mode_flag
    pub pred_mode: PredMode,
    /// Part mode: PART_2Nx2N for a skipped CU (7.4.9.5); `None` when part_mode was not read
    pub part_mode: Option<PartMode>,
    /// Intra prediction mode (not read by the scan)
    pub intra_mode: Option<IntraMode>,
    /// QpY (8.6.1), `None` when the CU's cu_qp_delta was not read
    pub qp: Option<i16>,
    /// Motion vectors in quarter-pel units: `None`, the merge candidates (8.5.3.2.2) are not
    /// derived
    pub mv_l0: Option<MotionVector>,
    pub mv_l1: Option<MotionVector>,
    /// Reference frame indices (not derived)
    pub ref_idx_l0: Option<i8>,
    pub ref_idx_l1: Option<i8>,
    /// Transform size (not read; a skipped CU has no transform tree)
    pub transform_size: Option<u8>,
    /// Depth in quadtree
    pub depth: u8,
}

/// Motion vector for HEVC (quarter-pel precision)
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

/// HEVC Coding Tree Unit (CTU)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodingTreeUnit {
    /// CTU position in pixels
    pub x: u32,
    /// CTU position in pixels
    pub y: u32,
    /// CTU size (normally 64)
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

/// What the scan read in one CTU, and what the slice header lets the spec infer for it.
#[derive(Debug, Clone, Default)]
struct CtuInfo {
    /// The coding units the scan read, in decoding order.
    cus: Vec<CodingUnit>,
    /// Intra for a CTU of an I slice (7.4.9.5).
    inferred_mode: Option<PredMode>,
    /// SliceQpY when cu_qp_delta_enabled_flag is 0 (7.4.9.14, 8.6.1).
    inferred_qp: Option<i16>,
}

/// The CTUs of one picture, as far as the scan read them.
struct PictureScan {
    ctu_size: u32,
    ctu_cols: u32,
    width: u32,
    height: u32,
    ctus: Vec<CtuInfo>,
    outcome: DecodeOutcome,
}

/// SliceQpY (7-54), in i16 so that hand-built header values cannot overflow.
fn slice_qp(header: &SliceHeader, pps: &Pps) -> i16 {
    26 + i16::from(pps.init_qp_minus26) + i16::from(header.slice_qp_delta)
}

/// Scan every slice segment of `nal_units` (one picture) with the PPSs among them and `sps`.
fn scan_picture(nal_units: &[NalUnit], sps: &Sps) -> Result<PictureScan, BitvueError> {
    let ppss = pps_map(nal_units);
    let ctu_size = ctb_size(sps);
    let width = sps.pic_width_in_luma_samples;
    let height = sps.pic_height_in_luma_samples;
    let (ctu_cols, _, total) = grid_size(width, height, ctu_size)?;

    // Slice segment headers in decoding order; a dependent segment takes the fields it does not
    // code from the preceding independent one (7.4.7.1).
    let sps_map = HashMap::from([(sps.sps_seq_parameter_set_id, sps.clone())]);
    let mut segments: Vec<(&NalUnit, SliceHeader, usize)> = Vec::new();
    let mut header_failed = false;
    let mut independent: Option<SliceHeader> = None;
    for nal in nal_units.iter().filter(|n| n.header.nal_unit_type.is_vcl()) {
        match crate::slice::parse_slice_segment_header_with_data_offset(
            &nal.payload,
            &sps_map,
            &ppss,
            nal.header.nal_unit_type,
            independent.as_ref(),
        ) {
            Ok((header, offset)) => {
                if !header.dependent_slice_segment_flag {
                    independent = Some(header.clone());
                }
                segments.push((nal, header, offset));
            }
            Err(e) => {
                abseil::vlog!(1, "slice segment header: {}", e);
                header_failed = true;
            }
        }
    }

    let mut ctus = vec![CtuInfo::default(); total];
    let mut end_conformant = !segments.is_empty() && !header_failed;
    if !header_failed {
        infer_from_headers(&segments, &ppss, &mut ctus);
    }
    for (nal, header, offset) in &segments {
        let pps = &ppss[&header.slice_pic_parameter_set_id];
        if header.slice_type == SliceType::I {
            end_conformant = false; // not scanned
            continue;
        }
        let (scan, cus) = scan_slice_cus(sps, pps, header, &nal.payload, *offset);
        match scan {
            Ok(scan) => end_conformant &= scan.reached_end,
            Err(e) => {
                abseil::vlog!(1, "CTU scan: {:?}", e);
                end_conformant = false;
            }
        }
        let qp = slice_qp(header, pps);
        let first_ctu = cus.first().map(|cu| ctb_addr(cu, ctu_size, ctu_cols));
        if let Some(first) = first_ctu {
            if ctus.get(first as usize).is_some_and(|c| !c.cus.is_empty()) {
                end_conformant = false; // a CTU read by two segments
                continue;
            }
        }
        for cu in &cus {
            let addr = ctb_addr(cu, ctu_size, ctu_cols) as usize;
            if let Some(ctu) = ctus.get_mut(addr) {
                ctu.cus
                    .push(coding_unit(cu, qp, pps.cu_qp_delta_enabled_flag));
            }
        }
    }
    let outcome = DecodeOutcome {
        units_total: total as u32,
        units_decoded: ctus.iter().filter(|c| !c.cus.is_empty()).count() as u32,
        end_conformant,
    };
    Ok(PictureScan {
        ctu_size,
        ctu_cols,
        width,
        height,
        ctus,
        outcome,
    })
}

/// CtbAddrInRs of the CTU holding `cu`.
fn ctb_addr(cu: &ScannedCu, ctu_size: u32, ctu_cols: u32) -> u32 {
    (cu.y / ctu_size) * ctu_cols + cu.x / ctu_size
}

/// A scanned coding unit of a slice with SliceQpY `qp`.
///
/// QpY: the scan stops at the first coding unit of the slice segment that is not skipped, so
/// every coding unit before it was skipped and coded no cu_qp_delta: qPY_PRED, and with it
/// QpY, is SliceQpY for all of them (8.6.1). The coding unit the scan stops at has SliceQpY only
/// when cu_qp_delta_enabled_flag is 0; otherwise its cu_qp_delta was not read.
fn coding_unit(cu: &ScannedCu, qp: i16, cu_qp_delta_enabled: bool) -> CodingUnit {
    let pred_mode = match cu.intra {
        _ if cu.skip => PredMode::Skip,
        Some(true) => PredMode::Intra,
        _ => PredMode::Inter,
    };
    CodingUnit {
        x: cu.x,
        y: cu.y,
        size: (1u32 << cu.log2_size).min(255) as u8,
        pred_mode,
        // A skipped coding unit is PART_2Nx2N (7.4.9.5: part_mode inferred).
        part_mode: cu.skip.then_some(PartMode::Part2Nx2N),
        intra_mode: None,
        qp: (cu.skip || !cu_qp_delta_enabled).then_some(qp),
        mv_l0: None,
        mv_l1: None,
        ref_idx_l0: None,
        ref_idx_l1: None,
        transform_size: None,
        depth: cu.depth,
    }
}

/// The values the spec infers from the segment headers (see the module docs) for every CTU of
/// a slice whose CTUs are known: from its slice_segment_address up to the next segment's.
/// Nothing is inferred with tiles (the segments then cover CTUs in tile scan, not raster scan)
/// or when two segments start at the same address.
fn infer_from_headers(
    segments: &[(&NalUnit, SliceHeader, usize)],
    ppss: &HashMap<u8, Pps>,
    ctus: &mut [CtuInfo],
) {
    let mut starts: Vec<(u32, &SliceHeader)> = segments
        .iter()
        .map(|(_, h, _)| (h.slice_segment_address, h))
        .collect();
    starts.sort_by_key(|(a, _)| *a);
    if starts.windows(2).any(|w| w[0].0 == w[1].0) {
        return;
    }
    for (i, &(start, header)) in starts.iter().enumerate() {
        let Some(pps) = ppss.get(&header.slice_pic_parameter_set_id) else {
            continue;
        };
        if pps.tiles_enabled_flag {
            return;
        }
        let end = starts
            .get(i + 1)
            .map_or(ctus.len(), |(next, _)| *next as usize)
            .min(ctus.len());
        for ctu in ctus.iter_mut().take(end).skip(start as usize) {
            if header.slice_type == SliceType::I {
                ctu.inferred_mode = Some(PredMode::Intra);
            }
            if !pps.cu_qp_delta_enabled_flag {
                ctu.inferred_qp = Some(slice_qp(header, pps));
            }
        }
    }
}

/// What the scan got through for the picture of `nal_units`: CTUs in the picture, CTUs with at
/// least one coding unit read, and whether every slice segment was scanned to its
/// end_of_slice_segment_flag and rbsp_slice_segment_trailing_bits() (with no segment header
/// failing to parse and no CTU read twice).
pub fn decode_outcome(nal_units: &[NalUnit], sps: &Sps) -> Result<DecodeOutcome, BitvueError> {
    Ok(scan_picture(nal_units, sps)?.outcome)
}

/// The [`Provenance`] of the grids of the picture of `nal_units`, from the same scan every
/// `extract_*_grid` uses:
///
/// - Verified: every CTU read and every slice segment ends with end_of_slice_segment_flag 1
///   and its rbsp_stop_one_bit as the last bit the arithmetic decoder read (9.3.4.3.5). The scan
///   reads no coded coding unit past its pred_mode_flag, so only pictures whose every coding unit
///   is skipped can be Verified.
/// - Unverified: some CTUs read; the scan stopped at a coded coding unit, an I slice, tiles, a
///   dependent slice segment or a desync.
/// - Scaffold: no CTU read (no slice segments, headers that do not parse, only I slices).
pub fn frame_provenance(nal_units: &[NalUnit], sps: &Sps) -> Provenance {
    decode_outcome(nal_units, sps).map_or(Provenance::Scaffold, |o| o.provenance())
}

/// Extract QP Grid from HEVC bitstream: per CTU, QpY of its first coding unit when it is known
/// (read, or inferred: see the module docs), [`QP_MISSING`] elsewhere.
pub fn extract_qp_grid(nal_units: &[NalUnit], sps: &Sps) -> Result<QPGrid, BitvueError> {
    let pic = scan_picture(nal_units, sps)?;
    let qp = pic
        .ctus
        .iter()
        .map(|ctu| {
            ctu.cus
                .first()
                .map_or(ctu.inferred_qp, |cu| cu.qp)
                .unwrap_or(QP_MISSING)
        })
        .collect();
    let grid_h = pic.ctus.len() as u32 / pic.ctu_cols;
    Ok(QPGrid::new(
        pic.ctu_cols,
        grid_h,
        pic.ctu_size,
        pic.ctu_size,
        qp,
        QP_MISSING,
    ))
}

/// Extract MV Grid from HEVC bitstream, in 16x16 blocks: the mode of the coding unit holding
/// each block's top-left sample when the scan read it (or Intra in an I slice, 7.4.9.5),
/// [`BlockMode::None`] elsewhere. Every motion vector is [`CoreMV::MISSING`]: skipped coding
/// units take theirs from merge candidates (8.5.3.2.2), which are not derived, and the scan
/// reads no motion data of other coding units.
pub fn extract_mv_grid(nal_units: &[NalUnit], sps: &Sps) -> Result<MVGrid, BitvueError> {
    const BLOCK: u32 = 16;
    let pic = scan_picture(nal_units, sps)?;
    let (cols, _, total) = grid_size(pic.width, pic.height, BLOCK)?;
    let mut modes = vec![BlockMode::None; total];
    let mut paint = |x: u32, y: u32, size: u32, mode: BlockMode| {
        let (bx0, by0) = (x.div_ceil(BLOCK), y.div_ceil(BLOCK));
        let (bx1, by1) = ((x + size).div_ceil(BLOCK), (y + size).div_ceil(BLOCK));
        for by in by0..by1 {
            for bx in bx0..bx1 {
                if let Some(m) = modes.get_mut((by * cols + bx) as usize) {
                    if bx < cols {
                        *m = mode;
                    }
                }
            }
        }
    };
    for (addr, ctu) in pic.ctus.iter().enumerate() {
        let addr = addr as u32;
        let (cx, cy) = (
            (addr % pic.ctu_cols) * pic.ctu_size,
            (addr / pic.ctu_cols) * pic.ctu_size,
        );
        if ctu.cus.is_empty() && ctu.inferred_mode == Some(PredMode::Intra) {
            paint(cx, cy, pic.ctu_size, BlockMode::Intra);
        }
        for cu in &ctu.cus {
            let mode = match cu.pred_mode {
                PredMode::Intra => BlockMode::Intra,
                PredMode::Inter => BlockMode::Inter,
                PredMode::Skip => BlockMode::Skip,
            };
            paint(cu.x, cu.y, u32::from(cu.size), mode);
        }
    }
    let missing = vec![CoreMV::MISSING; total];
    Ok(MVGrid::new(
        pic.width,
        pic.height,
        BLOCK,
        BLOCK,
        missing.clone(),
        missing,
        Some(modes),
    ))
}

/// Result of [`extract_prediction_mode_grid`]:
/// `(coded_width, coded_height, block_w, block_h, modes)` where `modes` is a
/// flat Vec (one entry per CTU) with values: 0 = Intra, 1 = Inter, 2 = Skip.
type PredictionModeGridResult = Result<(u32, u32, u32, u32, Vec<Option<u8>>), BitvueError>;

/// Extract prediction mode grid from HEVC bitstream.
///
/// Returns `(coded_width, coded_height, block_w, block_h, modes)` where `modes` is a flat Vec
/// (one entry per CTU) with the mode of the CTU's first coding unit: 0 = Intra, 1 = Inter,
/// 2 = Skip; Intra for a CTU of an I slice (7.4.9.5); `None` where the scan read nothing.
pub fn extract_prediction_mode_grid(nal_units: &[NalUnit], sps: &Sps) -> PredictionModeGridResult {
    let pic = scan_picture(nal_units, sps)?;
    let modes = pic
        .ctus
        .iter()
        .map(|ctu| {
            ctu.cus
                .first()
                .map(|cu| cu.pred_mode)
                .or(ctu.inferred_mode)
                .map(|m| match m {
                    PredMode::Intra => 0u8,
                    PredMode::Inter => 1u8,
                    PredMode::Skip => 2u8,
                })
        })
        .collect();
    Ok((pic.width, pic.height, pic.ctu_size, pic.ctu_size, modes))
}

/// Extract Partition Grid from HEVC bitstream: one block per skipped coding unit the scan read
/// (its real size and quadtree depth, PART_2Nx2N). The coding unit the scan stops at is left
/// out (its part_mode was not read), and so is every CTU it did not reach.
pub fn extract_partition_grid(
    nal_units: &[NalUnit],
    sps: &Sps,
) -> Result<PartitionGrid, BitvueError> {
    let pic = scan_picture(nal_units, sps)?;
    let mut grid = PartitionGrid::new(pic.width, pic.height, pic.ctu_size);
    for cu in pic.ctus.iter().flat_map(|ctu| &ctu.cus) {
        let Some(part_mode) = cu.part_mode else {
            continue;
        };
        let partition_type = match part_mode {
            PartMode::Part2Nx2N => PartitionType::None,
            PartMode::NxN => PartitionType::Split,
            PartMode::Part2NxN => PartitionType::Horz,
            PartMode::PartNx2N => PartitionType::Vert,
            _ => PartitionType::Split, // Asymmetric splits as split
        };
        grid.add_block(PartitionBlock::new(
            cu.x,
            cu.y,
            u32::from(cu.size),
            u32::from(cu.size),
            partition_type,
            cu.depth,
        ));
    }
    Ok(grid)
}

/// CtbSizeY of the SPS, kept to 16..=64 (CtbLog2SizeY 4..=6, 7.4.3.2.1) so a hand-built SPS
/// cannot overflow the shifts.
fn ctb_size(sps: &Sps) -> u32 {
    let log2 = u32::from(sps.log2_min_luma_coding_block_size_minus3)
        + 3
        + u32::from(sps.log2_diff_max_min_luma_coding_block_size);
    1 << log2.clamp(4, 6)
}

/// Every PPS among `nal_units` that parses, by pps_pic_parameter_set_id (a later one replaces an
/// earlier one with the same id).
fn pps_map(nal_units: &[NalUnit]) -> HashMap<u8, Pps> {
    nal_units
        .iter()
        .filter(|nal| nal.header.nal_unit_type == crate::nal::NalUnitType::PpsNut)
        .filter_map(|nal| crate::pps::parse_pps(&nal.payload).ok())
        .map(|pps| (pps.pps_pic_parameter_set_id, pps))
        .collect()
}

/// `width` x `height` in `block` x `block` blocks: (grid_w, grid_h, grid_w * grid_h), an error
/// when the count does not fit a u32 or is over [`MAX_GRID_BLOCKS`], the grid size limit the
/// H.264 grids have too (8K in 16x16 blocks is 129,600).
fn grid_size(width: u32, height: u32, block: u32) -> Result<(u32, u32, usize), BitvueError> {
    let grid_w = width.div_ceil(block);
    let grid_h = height.div_ceil(block);
    let total = grid_w.checked_mul(grid_h).ok_or_else(|| {
        BitvueError::Decode(format!("Grid dimensions too large: {}x{}", grid_w, grid_h))
    })? as usize;
    if total > MAX_GRID_BLOCKS {
        return Err(BitvueError::Decode(format!(
            "Grid of {grid_w}x{grid_h} blocks exceeds {MAX_GRID_BLOCKS} blocks"
        )));
    }
    Ok((grid_w, grid_h, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nal::{NalUnit, NalUnitHeader};
    use crate::sps::{ChromaFormat, Profile, Sps};

    fn create_test_sps(width: u32, height: u32) -> Sps {
        use crate::sps::ProfileTierLevel;
        Sps {
            sps_video_parameter_set_id: 0,
            sps_max_sub_layers_minus1: 0,
            sps_temporal_id_nesting_flag: true,
            profile_tier_level: ProfileTierLevel {
                general_profile_space: 0,
                general_tier_flag: false,
                general_profile_idc: Profile::Main,
                general_profile_compatibility_flags: 0,
                general_progressive_source_flag: true,
                general_interlaced_source_flag: false,
                general_non_packed_constraint_flag: true,
                general_frame_only_constraint_flag: true,
                general_level_idc: 0, // Level unspecified
                general_constraint_flags: 0,
                sub_layers: Vec::new(),
            },
            sps_seq_parameter_set_id: 0,
            chroma_format_idc: ChromaFormat::Chroma420,
            separate_colour_plane_flag: false,
            pic_width_in_luma_samples: width,
            pic_height_in_luma_samples: height,
            conformance_window_flag: false,
            conf_win_left_offset: 0,
            conf_win_right_offset: 0,
            conf_win_top_offset: 0,
            conf_win_bottom_offset: 0,
            bit_depth_luma_minus8: 0,
            bit_depth_chroma_minus8: 0,
            log2_max_pic_order_cnt_lsb_minus4: 0,
            sps_sub_layer_ordering_info_present_flag: false,
            sps_max_dec_pic_buffering_minus1: vec![0],
            sps_max_num_reorder_pics: vec![0],
            sps_max_latency_increase_plus1: vec![0],
            log2_min_luma_coding_block_size_minus3: 0,
            log2_diff_max_min_luma_coding_block_size: 3, // CTB 64
            log2_min_luma_transform_block_size_minus2: 0,
            log2_diff_max_min_luma_transform_block_size: 0,
            max_transform_hierarchy_depth_inter: 0,
            max_transform_hierarchy_depth_intra: 0,
            scaling_list_enabled_flag: false,
            amp_enabled_flag: false,
            sample_adaptive_offset_enabled_flag: false,
            pcm_enabled_flag: false,
            pcm: None,
            num_short_term_ref_pic_sets: 0,
            long_term_ref_pics_present_flag: false,
            num_long_term_ref_pics_sps: 0,
            scaling_list_data: None,
            st_ref_pic_sets: Vec::new(),
            lt_ref_pic_poc_lsb_sps: Vec::new(),
            used_by_curr_pic_lt_sps_flag: Vec::new(),
            sps_temporal_mvp_enabled_flag: false,
            strong_intra_smoothing_enabled_flag: false,
            vui_parameters_present_flag: false,
            vui_parameters: None,
            sps_extension: Default::default(),
        }
    }

    fn create_test_nal_unit(nal_type: crate::NalUnitType) -> NalUnit {
        NalUnit {
            header: NalUnitHeader {
                nal_unit_type: nal_type,
                nuh_layer_id: 0,
                nuh_temporal_id_plus1: 1,
            },
            offset: 0,
            size: 10,
            payload: vec![0; 10],
            raw_payload: vec![0; 10],
        }
    }

    #[test]
    fn test_pred_mode() {
        assert_eq!(PredMode::Intra, PredMode::Intra);
        assert_ne!(PredMode::Inter, PredMode::Skip);
    }

    #[test]
    fn test_ctu_add_cu() {
        let mut ctu = CodingTreeUnit::new(0, 0, 64);
        assert!(ctu.coding_units.is_empty());
        ctu.add_cu(CodingUnit {
            x: 0,
            y: 0,
            size: 64,
            pred_mode: PredMode::Skip,
            part_mode: Some(PartMode::Part2Nx2N),
            intra_mode: None,
            qp: Some(26),
            mv_l0: None,
            mv_l1: None,
            ref_idx_l0: None,
            ref_idx_l1: None,
            transform_size: None,
            depth: 0,
        });
        assert_eq!(ctu.coding_units.len(), 1);
    }

    /// Without slices, or with slice NAL units whose header does not parse (no parameter
    /// sets), nothing is decoded: every grid cell is missing and no block is made up (#1130).
    #[test]
    fn grids_of_undecoded_pictures_are_all_missing() {
        for (w, h) in [(160u32, 120u32), (640, 480), (1920, 1080)] {
            let sps = create_test_sps(w, h);
            for nals in [
                vec![],
                vec![create_test_nal_unit(crate::NalUnitType::IdrWRadl)],
                vec![create_test_nal_unit(crate::NalUnitType::TrailR)],
            ] {
                let qp = extract_qp_grid(&nals, &sps).unwrap();
                assert_eq!((qp.grid_w, qp.grid_h), (w.div_ceil(64), h.div_ceil(64)));
                assert!(qp.qp.iter().all(|&q| q == QP_MISSING));
                assert_eq!(qp.missing, QP_MISSING);
                let mv = extract_mv_grid(&nals, &sps).unwrap();
                assert_eq!((mv.coded_width, mv.coded_height), (w, h));
                assert!(mv.mode.unwrap().iter().all(|&m| m == BlockMode::None));
                assert!(mv.mv_l0.iter().all(|v| v.is_missing()));
                let (_, _, _, _, modes) = extract_prediction_mode_grid(&nals, &sps).unwrap();
                assert!(modes.iter().all(Option::is_none));
                let parts = extract_partition_grid(&nals, &sps).unwrap();
                assert!(parts.blocks.is_empty());
                assert_eq!(frame_provenance(&nals, &sps), Provenance::Scaffold);
                let o = decode_outcome(&nals, &sps).unwrap();
                assert_eq!(o.units_decoded, 0);
                assert!(!o.end_conformant);
            }
        }
    }

    /// The grids are capped at MAX_GRID_BLOCKS blocks, like the H.264 grids: 8K is within it in
    /// 16x16 MV blocks, a picture one 16x16 block over it is not, for every grid.
    #[test]
    fn grids_are_capped_at_max_grid_blocks() {
        let fits = create_test_sps(7680, 4320);
        assert_eq!(extract_mv_grid(&[], &fits).unwrap().mv_l0.len(), 480 * 270);
        assert!(extract_qp_grid(&[], &fits).is_ok());
        // 512 x 512 16x16 blocks is the cap; one more row is over.
        let at_cap = create_test_sps(512 * 16, 512 * 16);
        assert_eq!(
            extract_mv_grid(&[], &at_cap).unwrap().mv_l0.len(),
            MAX_GRID_BLOCKS
        );
        let over = create_test_sps(512 * 16, 513 * 16);
        let capped = |e: BitvueError| matches!(e, BitvueError::Decode(m) if m.contains("exceeds"));
        assert!(capped(extract_mv_grid(&[], &over).unwrap_err()));
        // The CTU grids: 16x16 CTBs (log2 4) over the cap.
        let mut small_ctb = create_test_sps(512 * 16, 513 * 16);
        small_ctb.log2_min_luma_coding_block_size_minus3 = 0;
        small_ctb.log2_diff_max_min_luma_coding_block_size = 1;
        assert!(capped(extract_qp_grid(&[], &small_ctb).unwrap_err()));
        assert!(capped(extract_partition_grid(&[], &small_ctb).unwrap_err()));
        assert!(capped(
            extract_prediction_mode_grid(&[], &small_ctb).unwrap_err()
        ));
        assert!(capped(decode_outcome(&[], &small_ctb).unwrap_err()));
        assert_eq!(frame_provenance(&[], &small_ctb), Provenance::Scaffold);
    }

    #[test]
    fn grids_reject_a_block_count_past_u32() {
        let sps = create_test_sps(u32::MAX, u32::MAX);
        assert!(extract_qp_grid(&[], &sps).is_err());
        assert!(extract_mv_grid(&[], &sps).is_err());
        assert!(extract_partition_grid(&[], &sps).is_err());
        assert!(extract_prediction_mode_grid(&[], &sps).is_err());
        assert_eq!(frame_provenance(&[], &sps), Provenance::Scaffold);
    }

    /// A skipped coding unit: Skip, PART_2Nx2N, SliceQpY; no motion vector (merge candidates
    /// are not derived). A coded one: its pred_mode_flag, and SliceQpY only without
    /// cu_qp_delta.
    #[test]
    fn scanned_coding_units_report_what_was_read() {
        let skip = ScannedCu {
            x: 16,
            y: 32,
            log2_size: 4,
            depth: 2,
            skip: true,
            intra: None,
        };
        let cu = coding_unit(&skip, 30, true);
        assert_eq!(cu.pred_mode, PredMode::Skip);
        assert_eq!(cu.part_mode, Some(PartMode::Part2Nx2N));
        assert_eq!((cu.x, cu.y, cu.size, cu.depth), (16, 32, 16, 2));
        assert_eq!(cu.qp, Some(30));
        assert_eq!(
            (cu.mv_l0, cu.ref_idx_l0, cu.transform_size),
            (None, None, None)
        );
        for (intra, mode) in [(true, PredMode::Intra), (false, PredMode::Inter)] {
            let coded = ScannedCu {
                skip: false,
                intra: Some(intra),
                ..skip
            };
            let with_delta = coding_unit(&coded, 30, true);
            assert_eq!(with_delta.pred_mode, mode);
            assert_eq!(with_delta.part_mode, None);
            assert_eq!(with_delta.qp, None);
            assert_eq!(coding_unit(&coded, 30, false).qp, Some(30));
        }
    }
}
