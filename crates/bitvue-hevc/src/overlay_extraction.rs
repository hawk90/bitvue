//! Overlay data extraction from HEVC/H.265 bitstreams
//!
//! This module provides functions to extract QP heatmap, motion vector,
//! and CTU partition information for visualization overlays.
//!
//! Only what the CABAC walk of the slice data ([`crate::ctu_scan`]) actually read is reported:
//! every coding unit of every CTU the walk parsed to its end (#1137). A CTU the walk did not
//! finish (an unsupported tool, a desync, a header that does not parse) has no value in any
//! grid; nothing is filled in with a base QP, zero motion, "Inter" or a CTU-sized 2Nx2N block,
//! and nothing is inferred from the slice header. Motion vectors are not derived (merge
//! candidates and motion vector predictors need the motion of other pictures).
//! [`frame_provenance`] says how much of the picture was read.
//!
//! ## Data Flow
//!
//! 1. **NAL Units** → parse_nal_units() → Vec<NalUnit>
//! 2. **Slice Data** → [`crate::ctu_scan::walk_picture`] → coding units by CTU + DecodeOutcome
//! 3. **CTUs** → extract_*_grid() → overlay grids

use crate::ctu_scan::{walk_picture, CuPred, PictureWalk, Segment, WalkedCu};
use crate::nal::NalUnit;
use crate::pps::Pps;
use crate::slice::SliceHeader;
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

/// What the walk read in one CTU.
#[derive(Debug, Clone, Default)]
struct CtuInfo {
    /// The coding units the walk read, in decoding order (empty when the CTU was not parsed to
    /// its end).
    cus: Vec<CodingUnit>,
}

/// The CTUs of one picture, as far as the walk read them.
struct PictureScan {
    ctu_size: u32,
    ctu_cols: u32,
    width: u32,
    height: u32,
    ctus: Vec<CtuInfo>,
    /// The coding units the walk read, as parsed (prediction units included).
    walked: Vec<WalkedCu>,
    outcome: DecodeOutcome,
}

/// What became of one VCL NAL unit of a picture in [`walk_vcl_units`].
#[derive(Debug, Clone)]
pub enum VclUnitWalk {
    /// nuh_layer_id above 0: only the base layer is walked.
    LayerAboveZero,
    /// A reserved VCL NAL unit type (RSV_VCL_N10..RSV_VCL31): a decoder ignores it.
    Reserved,
    /// The slice segment header did not parse (with the SPS given and the PPSs of the
    /// picture's units); the error.
    HeaderError(String),
    /// The header parsed and the segment was handed to the CABAC walk.
    Walked {
        /// The slice segment header (a dependent segment with the fields of the independent one
        /// before it, 7.4.7.1).
        header: Box<SliceHeader>,
        /// The byte of the RBSP (after the NAL unit header) where slice_segment_data() starts.
        data_offset: usize,
        /// Index of the segment in [`PictureWalk::segments`] (and [`WalkedCu::segment`]).
        segment: usize,
    },
}

/// The CABAC walk of one picture, per VCL NAL unit.
#[derive(Debug, Clone, Default)]
pub struct VclWalk {
    /// The walk ([`crate::ctu_scan::walk_picture`]) of the segments that were handed to it.
    pub walk: PictureWalk,
    /// Every VCL NAL unit of the input: its index in the input and what became of it.
    pub units: Vec<(usize, VclUnitWalk)>,
}

impl VclWalk {
    /// Every VCL NAL unit of layer 0 has a header that parsed, and there is at least one.
    pub fn headers_ok(&self) -> bool {
        !self.units.is_empty()
            && self
                .units
                .iter()
                .all(|(_, u)| matches!(u, VclUnitWalk::Walked { .. }))
    }
}

/// Walk the slice segments of `nal_units` (one picture: its parameter sets, then its access
/// unit) with the PPSs of layer 0 among them and `sps`.
pub fn walk_vcl_units(nal_units: &[NalUnit], sps: &Sps, trace: bool) -> VclWalk {
    let ppss = pps_map(nal_units);
    // Slice segment headers in decoding order; a dependent segment takes the fields it does not
    // code from the preceding independent one (7.4.7.1).
    let sps_map = HashMap::from([(sps.sps_seq_parameter_set_id, sps.clone())]);
    let mut units: Vec<(usize, VclUnitWalk)> = Vec::new();
    let mut parsed: Vec<(usize, SliceHeader, usize)> = Vec::new();
    let mut independent: Option<SliceHeader> = None;
    for (index, nal) in nal_units.iter().enumerate() {
        let nal_type = nal.header.nal_unit_type;
        if !nal_type.is_vcl() {
            continue;
        }
        if nal.header.nuh_layer_id != 0 {
            units.push((index, VclUnitWalk::LayerAboveZero));
            continue;
        }
        if is_reserved_vcl(nal_type) {
            units.push((index, VclUnitWalk::Reserved));
            continue;
        }
        match crate::slice::parse_slice_segment_header_with_data_offset(
            &nal.payload,
            &sps_map,
            &ppss,
            nal_type,
            independent.as_ref(),
        ) {
            Ok((header, offset)) => {
                if !header.dependent_slice_segment_flag {
                    independent = Some(header.clone());
                }
                parsed.push((index, header, offset));
                // filled in below
                units.push((index, VclUnitWalk::HeaderError(String::new())));
            }
            Err(e) => {
                abseil::vlog!(1, "slice segment header: {}", e);
                units.push((index, VclUnitWalk::HeaderError(e.to_string())));
            }
        }
    }
    let mut segments: Vec<Segment<'_>> = Vec::new();
    let mut walked: Vec<(usize, usize)> = Vec::new();
    for (index, header, offset) in &parsed {
        match ppss.get(&header.slice_pic_parameter_set_id) {
            Some(pps) => {
                walked.push((*index, segments.len()));
                segments.push(Segment {
                    header,
                    pps,
                    data: &nal_units[*index].payload,
                    raw: Some(&nal_units[*index].raw_payload),
                    data_offset: *offset,
                });
            }
            None => {
                let missing = format!(
                    "no PPS with pps_pic_parameter_set_id {}",
                    header.slice_pic_parameter_set_id
                );
                if let Some(unit) = units.iter_mut().find(|(i, _)| i == index) {
                    unit.1 = VclUnitWalk::HeaderError(missing);
                }
            }
        }
    }
    let walk = walk_picture(sps, &segments, trace);
    for (index, header, offset) in parsed {
        if let Some(&(_, segment)) = walked.iter().find(|(i, _)| *i == index) {
            if let Some(unit) = units.iter_mut().find(|(i, _)| *i == index) {
                unit.1 = VclUnitWalk::Walked {
                    header: Box::new(header),
                    data_offset: offset,
                    segment,
                };
            }
        }
    }
    VclWalk { walk, units }
}

/// RSV_VCL_N10..RSV_VCL_R15, RSV_IRAP_VCL22..23, RSV_VCL24..31 (Table 7-1).
fn is_reserved_vcl(nal_type: crate::nal::NalUnitType) -> bool {
    matches!(nal_type as u8, 10..=15 | 22..=31)
}

/// The walk of the slice segments of `nal_units` (one picture) with the PPSs among them and
/// `sps`, and whether every VCL NAL unit's slice segment header parsed (with its PPS present):
/// a unit of a layer above 0 or of a reserved type counts as not parsed.
pub(crate) fn walk_nal_units(nal_units: &[NalUnit], sps: &Sps, trace: bool) -> (PictureWalk, bool) {
    let vcl = walk_vcl_units(nal_units, sps, trace);
    let ok = vcl.headers_ok();
    (vcl.walk, ok)
}

/// Walk every slice segment of `nal_units` (one picture) with the PPSs among them and `sps`.
fn scan_picture(nal_units: &[NalUnit], sps: &Sps) -> Result<PictureScan, BitvueError> {
    let ctu_size = ctb_size(sps);
    let width = sps.pic_width_in_luma_samples;
    let height = sps.pic_height_in_luma_samples;
    let (ctu_cols, _, total) = grid_size(width, height, ctu_size)?;
    let (walk, headers_ok) = walk_nal_units(nal_units, sps, false);
    let mut end_conformant = headers_ok;
    for s in &walk.segments {
        if let Err(e) = &s.result {
            abseil::vlog!(1, "CTU walk at CTB {}: {:?}", s.first_ctb, e);
            end_conformant = false;
        }
    }
    let mut ctus = vec![CtuInfo::default(); total];
    for cu in &walk.cus {
        let addr = ((cu.y / ctu_size) * ctu_cols + cu.x / ctu_size) as usize;
        if let Some(ctu) = ctus.get_mut(addr) {
            ctu.cus.push(coding_unit(cu));
        }
    }
    let decoded = walk.decoded.iter().filter(|&&d| d).count() as u32;
    let outcome = DecodeOutcome {
        units_total: total as u32,
        units_decoded: decoded,
        end_conformant,
    };
    Ok(PictureScan {
        ctu_size,
        ctu_cols,
        width,
        height,
        ctus,
        walked: walk.cus,
        outcome,
    })
}

/// The block grids of one picture from one walk (each `extract_*_grid` walks the picture on its
/// own), at the smallest coding block size: every cell is the value of the coding unit (or, for
/// reference indices, the prediction unit) holding the cell's top-left sample, `None` /
/// [`QP_MISSING`] where the walk did not read one.
#[derive(Debug, Clone)]
pub struct PictureGrids {
    /// What the walk got through ([`decode_outcome`]).
    pub outcome: DecodeOutcome,
    /// CtbSizeY.
    pub ctu_size: u32,
    /// pic_width / pic_height_in_luma_samples.
    pub width: u32,
    pub height: u32,
    /// Cell size: MinCbSizeY, doubled while the grid would have more than [`MAX_GRID_BLOCKS`]
    /// cells.
    pub block: u32,
    pub grid_w: u32,
    pub grid_h: u32,
    /// QpY (8.6.1) per cell, [`QP_MISSING`] where no coding unit was read.
    pub qp: QPGrid,
    /// CuPredMode per cell: 0 MODE_INTRA, 1 MODE_INTER, 2 MODE_SKIP.
    pub pred_mode: Vec<Option<u8>>,
    /// ref_idx_l0 / ref_idx_l1 of the prediction unit per cell, where it was coded (or inferred
    /// 0 with one active reference, 7.4.9.6) for a prediction unit that is not merged. `None`
    /// also for intra, skipped and merged prediction units (merge candidates are not derived)
    /// and lists the unit does not use; `pred_mode` tells read cells from unread ones.
    pub ref_idx_l0: Vec<Option<u8>>,
    pub ref_idx_l1: Vec<Option<u8>>,
    /// One block per coding unit read ([`extract_partition_grid`]).
    pub partition: PartitionGrid,
    /// Modes per 16x16 block, every vector missing ([`extract_mv_grid`]).
    pub mv: MVGrid,
}

impl PictureGrids {
    pub fn provenance(&self) -> Provenance {
        self.outcome.provenance()
    }
}

/// [`PictureGrids`] of the picture of `nal_units`.
pub fn picture_grids(nal_units: &[NalUnit], sps: &Sps) -> Result<PictureGrids, BitvueError> {
    let pic = scan_picture(nal_units, sps)?;
    let min_cb = 1u32
        << (u32::from(sps.log2_min_luma_coding_block_size_minus3) + 3)
            .clamp(3, pic.ctu_size.ilog2());
    let mut block = min_cb;
    let (grid_w, grid_h, total) = loop {
        match grid_size(pic.width, pic.height, block) {
            Ok(size) => break size,
            Err(e) if block >= pic.ctu_size => return Err(e),
            Err(_) => block *= 2,
        }
    };
    // The cells whose top-left sample is inside the rectangle.
    let cells = |x: u32, y: u32, w: u32, h: u32| {
        let (bx0, by0) = (x.div_ceil(block), y.div_ceil(block));
        let bx1 = x.saturating_add(w).div_ceil(block).min(grid_w);
        let by1 = y.saturating_add(h).div_ceil(block).min(grid_h);
        (by0..by1).flat_map(move |by| (bx0..bx1).map(move |bx| (by * grid_w + bx) as usize))
    };
    let mut qp = vec![QP_MISSING; total];
    let mut pred_mode = vec![None; total];
    let mut ref_idx_l0 = vec![None; total];
    let mut ref_idx_l1 = vec![None; total];
    for cu in &pic.walked {
        let size = 1u32 << cu.log2_size.min(6);
        let mode = match cu.pred {
            CuPred::Intra => 0,
            CuPred::Inter => 1,
            CuPred::Skip => 2,
        };
        for cell in cells(cu.x, cu.y, size, size) {
            qp[cell] = cu.qp_y.clamp(i32::from(i16::MIN) + 1, i32::from(i16::MAX)) as i16;
            pred_mode[cell] = Some(mode);
        }
        for pu in &cu.pus {
            for cell in cells(pu.x, pu.y, pu.w, pu.h) {
                ref_idx_l0[cell] = pu.ref_idx[0];
                ref_idx_l1[cell] = pu.ref_idx[1];
            }
        }
    }
    let qp = QPGrid::new(grid_w, grid_h, block, block, qp, QP_MISSING);
    let partition = partition_grid_of(&pic);
    let mv = mv_grid_of(&pic)?;
    Ok(PictureGrids {
        outcome: pic.outcome,
        ctu_size: pic.ctu_size,
        width: pic.width,
        height: pic.height,
        block,
        grid_w,
        grid_h,
        qp,
        pred_mode,
        ref_idx_l0,
        ref_idx_l1,
        partition,
        mv,
    })
}

/// A walked coding unit. Motion vectors are not derived (merge candidates, 8.5.3.2.2, and
/// motion vector predictors need other pictures); ref_idx is what was coded for a prediction
/// unit that is not merged.
fn coding_unit(cu: &WalkedCu) -> CodingUnit {
    let pred_mode = match cu.pred {
        CuPred::Skip => PredMode::Skip,
        CuPred::Intra => PredMode::Intra,
        CuPred::Inter => PredMode::Inter,
    };
    let part_mode = match cu.part_mode {
        1 => PartMode::Part2NxN,
        2 => PartMode::PartNx2N,
        3 => PartMode::NxN,
        4 => PartMode::Part2NxnU,
        5 => PartMode::Part2NxnD,
        6 => PartMode::PartnLx2N,
        7 => PartMode::PartnRx2N,
        _ => PartMode::Part2Nx2N,
    };
    let intra_mode = cu.intra_luma.first().map(|&m| match m {
        0 => IntraMode::Planar,
        1 => IntraMode::Dc,
        m => IntraMode::Angular(m),
    });
    let first_pu = cu.pus.first();
    let ref_idx = |list: usize| first_pu.and_then(|pu| pu.ref_idx[list]).map(|r| r as i8);
    CodingUnit {
        x: cu.x,
        y: cu.y,
        size: (1u32 << cu.log2_size).min(255) as u8,
        pred_mode,
        part_mode: Some(part_mode),
        intra_mode,
        qp: Some(cu.qp_y as i16),
        mv_l0: None,
        mv_l1: None,
        ref_idx_l0: ref_idx(0),
        ref_idx_l1: ref_idx(1),
        transform_size: cu.tu_log2.map(|(min, _)| 1u8 << min),
        depth: cu.depth,
    }
}

/// What the walk got through for the picture of `nal_units`: CTUs in the picture, CTUs parsed to
/// their end, and whether every slice segment was walked to its end_of_slice_segment_flag and
/// rbsp_slice_segment_trailing_bits() with every substream at its entry point (and no segment
/// header failing to parse).
pub fn decode_outcome(nal_units: &[NalUnit], sps: &Sps) -> Result<DecodeOutcome, BitvueError> {
    Ok(scan_picture(nal_units, sps)?.outcome)
}

/// The [`Provenance`] of the grids of the picture of `nal_units`, from the same walk every
/// `extract_*_grid` uses:
///
/// - Verified: every CTU parsed and every slice segment ends with end_of_slice_segment_flag 1
///   and its rbsp_stop_one_bit as the last bit the arithmetic decoder read (9.3.4.3.5), every
///   substream ending at the next entry point.
/// - Unverified: some CTUs parsed; the walk stopped at an unsupported tool or a desync.
/// - Scaffold: no CTU parsed (no slice segments, headers that do not parse).
pub fn frame_provenance(nal_units: &[NalUnit], sps: &Sps) -> Provenance {
    decode_outcome(nal_units, sps).map_or(Provenance::Scaffold, |o| o.provenance())
}

/// Extract QP Grid from HEVC bitstream: per CTU, QpY (8.6.1) of its first coding unit when the
/// CTU was walked, [`QP_MISSING`] elsewhere.
pub fn extract_qp_grid(nal_units: &[NalUnit], sps: &Sps) -> Result<QPGrid, BitvueError> {
    let pic = scan_picture(nal_units, sps)?;
    let qp = pic
        .ctus
        .iter()
        .map(|ctu| ctu.cus.first().and_then(|cu| cu.qp).unwrap_or(QP_MISSING))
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
/// each block's top-left sample when the walk read it, [`BlockMode::None`] elsewhere. Every
/// motion vector is [`CoreMV::MISSING`]: merge candidates (8.5.3.2.2) and motion vector
/// predictors (8.5.3.2.6) need the motion of other pictures and are not derived.
pub fn extract_mv_grid(nal_units: &[NalUnit], sps: &Sps) -> Result<MVGrid, BitvueError> {
    mv_grid_of(&scan_picture(nal_units, sps)?)
}

fn mv_grid_of(pic: &PictureScan) -> Result<MVGrid, BitvueError> {
    const BLOCK: u32 = 16;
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
    for ctu in &pic.ctus {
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
/// 2 = Skip; `None` where the walk did not parse the CTU.
pub fn extract_prediction_mode_grid(nal_units: &[NalUnit], sps: &Sps) -> PredictionModeGridResult {
    let pic = scan_picture(nal_units, sps)?;
    let modes = pic
        .ctus
        .iter()
        .map(|ctu| {
            ctu.cus.first().map(|cu| cu.pred_mode).map(|m| match m {
                PredMode::Intra => 0u8,
                PredMode::Inter => 1u8,
                PredMode::Skip => 2u8,
            })
        })
        .collect();
    Ok((pic.width, pic.height, pic.ctu_size, pic.ctu_size, modes))
}

/// Extract Partition Grid from HEVC bitstream: one block per coding unit the walk read (its
/// real size, quadtree depth and PartMode). CTUs the walk did not parse have no block.
pub fn extract_partition_grid(
    nal_units: &[NalUnit],
    sps: &Sps,
) -> Result<PartitionGrid, BitvueError> {
    Ok(partition_grid_of(&scan_picture(nal_units, sps)?))
}

fn partition_grid_of(pic: &PictureScan) -> PartitionGrid {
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
    grid
}

/// CtbSizeY of the SPS, kept to 16..=64 (CtbLog2SizeY 4..=6, 7.4.3.2.1) so a hand-built SPS
/// cannot overflow the shifts.
fn ctb_size(sps: &Sps) -> u32 {
    let log2 = u32::from(sps.log2_min_luma_coding_block_size_minus3)
        + 3
        + u32::from(sps.log2_diff_max_min_luma_coding_block_size);
    1 << log2.clamp(4, 6)
}

/// Every PPS of layer 0 among `nal_units` that parses, by pps_pic_parameter_set_id (a later one replaces an
/// earlier one with the same id).
fn pps_map(nal_units: &[NalUnit]) -> HashMap<u8, Pps> {
    nal_units
        .iter()
        .filter(|nal| {
            nal.header.nal_unit_type == crate::nal::NalUnitType::PpsNut
                && nal.header.nuh_layer_id == 0
        })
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

    /// A walked coding unit keeps what was parsed; no motion vector (merge candidates and
    /// predictors are not derived).
    #[test]
    fn walked_coding_units_report_what_was_read() {
        let walked = WalkedCu {
            x: 16,
            y: 32,
            log2_size: 4,
            depth: 2,
            pred: CuPred::Inter,
            part_mode: 6,
            pcm: false,
            transquant_bypass: false,
            intra_luma: Vec::new(),
            intra_chroma: Vec::new(),
            pus: vec![crate::ctu_scan::PredictionUnit {
                x: 16,
                y: 32,
                w: 4,
                h: 16,
                merge_idx: None,
                inter_dir: Some(3),
                ref_idx: [Some(1), Some(0)],
                mvd: [Some((1, -1)), Some((0, 0))],
                mvp: [Some(0), Some(1)],
            }],
            qp_y: 30,
            tu_log2: Some((2, 3)),
            segment: 0,
        };
        let cu = coding_unit(&walked);
        assert_eq!(cu.pred_mode, PredMode::Inter);
        assert_eq!(cu.part_mode, Some(PartMode::PartnLx2N));
        assert_eq!((cu.x, cu.y, cu.size, cu.depth), (16, 32, 16, 2));
        assert_eq!(cu.qp, Some(30));
        assert_eq!((cu.ref_idx_l0, cu.ref_idx_l1), (Some(1), Some(0)));
        assert_eq!((cu.mv_l0, cu.transform_size), (None, Some(4)));
        let intra = coding_unit(&WalkedCu {
            pred: CuPred::Intra,
            part_mode: 3,
            intra_luma: vec![26, 1, 0, 2],
            pus: Vec::new(),
            ..walked
        });
        assert_eq!(intra.intra_mode, Some(IntraMode::Angular(26)));
        assert_eq!(intra.part_mode, Some(PartMode::NxN));
        assert_eq!((intra.ref_idx_l0, intra.ref_idx_l1), (None, None));
    }
}
