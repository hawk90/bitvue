//! Overlay grid extraction: the public `extract_*_grid` entry points and the picture's
//! [`Provenance`].
//!
//! Every grid is built from one walk of the picture's slices ([`walk_picture`]): a cell holds a
//! value only when the walk read that macroblock (placed by its address, so slices in any order
//! and of any number land where they belong). A macroblock the walk did not read is `None`,
//! [`QP_MISSING`], [`CoreMV::MISSING`] / [`BlockMode::None`], or has no partition block: nothing
//! is filled in with the slice QP, a base QP, zero motion or a guessed type (#1130).
//! [`frame_provenance`] says how much of the picture that is.
//!
//! `nal_units` is meant to be one picture (access unit). Its SPS / PPS NAL units are used; `sps`
//! is used when the slices' SPS is not among them. A macroblock read by two slices (two
//! pictures passed, or overlapping slices) keeps the first and the picture is not verified.

use crate::nal::{NalUnit, NalUnitType};
use crate::pps::{parse_pps, Pps};
use crate::sps::Sps;
use bitvue_engine::{
    decode_provenance::{DecodeOutcome, Provenance},
    mv_overlay::{BlockMode, MVGrid, MotionVector as CoreMV},
    partition_grid::{PartitionBlock, PartitionGrid},
    qp_heatmap::{QPGrid, QP_MISSING},
    BitvueError,
};
use std::collections::HashMap;

use super::slice_mbs::*;
use super::types::*;

/// (grid_x, grid_y, block_w, block_h, values) for a single-plane u8 overlay grid.
pub(super) type U8GridResult = Result<(u32, u32, u32, u32, Vec<Option<u8>>), BitvueError>;

/// (grid_x, grid_y, block_w, block_h, l0_values, l1_values) for a dual-plane i8 overlay grid.
pub(super) type I8DualGridResult =
    Result<(u32, u32, u32, u32, Vec<Option<i8>>, Vec<Option<i8>>), BitvueError>;

/// Build SPS and PPS maps from NAL unit list.
pub(super) fn build_parameter_maps(nal_units: &[NalUnit]) -> (HashMap<u8, Sps>, HashMap<u8, Pps>) {
    let mut sps_map: HashMap<u8, Sps> = HashMap::new();
    let mut pps_map: HashMap<u8, Pps> = HashMap::new();
    for nal in nal_units {
        match nal.header.nal_unit_type {
            NalUnitType::Sps => {
                if let Ok(sps) = crate::sps::parse_sps(&nal.payload) {
                    sps_map.insert(sps.seq_parameter_set_id, sps);
                }
            }
            NalUnitType::Pps => {
                if let Ok(pps) = parse_pps(&nal.payload) {
                    pps_map.insert(pps.pic_parameter_set_id, pps);
                }
            }
            _ => {}
        }
    }
    (sps_map, pps_map)
}

/// The macroblocks of one picture by address, as far as the slice walks read them.
pub(super) struct PictureWalk {
    /// PicWidthInMbs, PicHeightInMbs.
    pub(super) width_mbs: u32,
    pub(super) height_mbs: u32,
    /// One entry per macroblock address; `None` where no walk read the macroblock.
    pub(super) mbs: Vec<Option<Macroblock>>,
    pub(super) outcome: DecodeOutcome,
}

/// Walk every slice of `nal_units` (see the module docs).
pub(super) fn walk_picture(nal_units: &[NalUnit], sps: &Sps) -> Result<PictureWalk, BitvueError> {
    let (mut sps_map, pps_map) = build_parameter_maps(nal_units);
    sps_map
        .entry(sps.seq_parameter_set_id)
        .or_insert_with(|| sps.clone());

    let mut walks = Vec::new();
    let mut slice_failed = false;
    for nal in nal_units
        .iter()
        .filter(|n| n.header.nal_unit_type.has_slice_header())
    {
        match parse_slice_macroblocks(nal, &sps_map, &pps_map) {
            // A redundant coded picture's slices (7.4.3) and the colour planes 1 and 2 of a
            // separate_colour_plane_flag picture are not the primary luma picture.
            Ok(w) if w.header.redundant_pic_cnt > 0 || w.header.colour_plane_id > 0 => {}
            Ok(w) => walks.push(w),
            Err(e) => {
                abseil::vlog!(1, "slice not walked: {}", e);
                slice_failed = true;
            }
        }
    }

    let (width_mbs, height_mbs) = match walks.first() {
        Some(w) => (w.pic_width_in_mbs, w.pic_size_in_mbs / w.pic_width_in_mbs),
        None => picture_size_in_mbs(sps, false),
    };
    let total = grid_cells(width_mbs, height_mbs)?;

    let mut mbs: Vec<Option<Macroblock>> = vec![None; total];
    let mut end_conformant = !walks.is_empty() && !slice_failed;
    for walk in walks {
        if walk.pic_width_in_mbs != width_mbs || walk.pic_size_in_mbs as usize != total {
            end_conformant = false; // a slice of another picture size
            continue;
        }
        end_conformant &= walk.complete;
        for mb in walk.mbs {
            match &mut mbs[mb.mb_addr as usize] {
                Some(_) => end_conformant = false,
                slot => *slot = Some(mb),
            }
        }
    }
    let outcome = DecodeOutcome {
        units_total: total as u32,
        units_decoded: mbs.iter().filter(|m| m.is_some()).count() as u32,
        end_conformant,
    };
    Ok(PictureWalk {
        width_mbs,
        height_mbs,
        mbs,
        outcome,
    })
}

/// What the slice-data walk read from one slice NAL unit of a picture: [`picture_slices`].
#[derive(Debug, Clone)]
pub struct SliceMacroblocks {
    /// The slice header.
    pub header: crate::slice::SliceHeader,
    /// Bit position in the NAL unit's RBSP (`NalUnit::payload`, emulation prevention bytes
    /// removed) where slice_data() starts: right after the slice header (after slice_id for a
    /// slice data partition A).
    pub data_start_bit: usize,
    /// The macroblocks the walk read, in decoding order; a macroblock it did not reach is not
    /// here (nothing is made up for it).
    pub macroblocks: Vec<Macroblock>,
    /// Every macroblock of the slice was read and its data ends at rbsp_slice_trailing_bits().
    pub complete: bool,
}

/// The walk of every slice NAL unit of `nal_units` (one picture, as for the `extract_*_grid`
/// functions), in order: the index of the NAL unit in `nal_units` and what the walk read, or why
/// it read nothing (the header does not parse, a parameter set is missing, or the slice is of a
/// kind the walk does not follow: MBAFF, slice groups, SI). The grids and [`frame_provenance`]
/// come from the same walks; redundant slices and colour planes 1 and 2 are listed here but are
/// not in the grids.
pub fn picture_slices(
    nal_units: &[NalUnit],
    sps: &Sps,
) -> Vec<(usize, Result<SliceMacroblocks, BitvueError>)> {
    let (mut sps_map, pps_map) = build_parameter_maps(nal_units);
    sps_map
        .entry(sps.seq_parameter_set_id)
        .or_insert_with(|| sps.clone());
    nal_units
        .iter()
        .enumerate()
        .filter(|(_, n)| n.header.nal_unit_type.has_slice_header())
        .map(|(index, nal)| {
            let walk = parse_slice_macroblocks(nal, &sps_map, &pps_map).map(|w| SliceMacroblocks {
                header: w.header,
                data_start_bit: w.data_start_bit,
                macroblocks: w.mbs,
                complete: w.complete,
            });
            (index, walk)
        })
        .collect()
}

/// `width` x `height` macroblocks, or an error when the count overflows u32 or exceeds
/// [`bitvue_engine::limits::MAX_GRID_BLOCKS`].
fn grid_cells(width: u32, height: u32) -> Result<usize, BitvueError> {
    let total = width.checked_mul(height).ok_or_else(|| {
        BitvueError::Decode(format!("Grid dimensions too large: {}x{}", width, height))
    })? as usize;
    if total > bitvue_engine::limits::MAX_GRID_BLOCKS {
        return Err(BitvueError::Decode(format!(
            "Grid of {width}x{height} macroblocks exceeds {} blocks",
            bitvue_engine::limits::MAX_GRID_BLOCKS
        )));
    }
    Ok(total)
}

/// What the walk got through for the picture of `nal_units`: macroblocks in the picture,
/// macroblocks read, and whether every slice walked ended at its rbsp_slice_trailing_bits()
/// (with no slice failing to parse and no macroblock read twice).
pub fn decode_outcome(nal_units: &[NalUnit], sps: &Sps) -> Result<DecodeOutcome, BitvueError> {
    Ok(walk_picture(nal_units, sps)?.outcome)
}

/// The [`Provenance`] of the grids of the picture of `nal_units`, from the same walk every
/// `extract_*_grid` uses:
///
/// - Verified: every macroblock read, and every slice's data ends where 7.3.4 says (CAVLC:
///   more_rbsp_data() false exactly at the rbsp_stop_one_bit; CABAC: end_of_slice_flag 1 with the
///   stop bit as the last bit read). CAVLC slices are read whole, residual included; CABAC
///   slices only when every macroblock is skipped.
/// - Unverified: some macroblocks read, the rest stopped at (a CABAC coded macroblock, an
///   MBAFF / FMO / SI slice, a desync or a value out of range).
/// - Scaffold: no macroblock read (no slices, headers that do not parse, CABAC I slices, a
///   picture size the grids refuse).
pub fn frame_provenance(nal_units: &[NalUnit], sps: &Sps) -> Provenance {
    decode_outcome(nal_units, sps).map_or(Provenance::Scaffold, |o| o.provenance())
}

/// Extract QP Grid from H.264 bitstream: QP_Y of every macroblock the walk read, [`QP_MISSING`]
/// elsewhere (the grid's `missing` marker).
pub fn extract_qp_grid(nal_units: &[NalUnit], sps: &Sps) -> Result<QPGrid, BitvueError> {
    let pic = walk_picture(nal_units, sps)?;
    let qp = pic
        .mbs
        .iter()
        .map(|mb| mb.as_ref().and_then(|mb| mb.qp).unwrap_or(QP_MISSING))
        .collect();
    Ok(QPGrid::new(
        pic.width_mbs,
        pic.height_mbs,
        16,
        16,
        qp,
        QP_MISSING,
    ))
}

/// Extract MV Grid from H.264 bitstream: the block mode of every macroblock the walk read
/// ([`BlockMode::None`] elsewhere). Every motion vector is [`CoreMV::MISSING`]: the walk reads
/// mvd_lX, and the MV needs the predictor (8.4.1.3) and, for skipped and direct macroblocks,
/// the derivation of 8.4.1.1 / 8.4.1.2, neither of which is done here.
pub fn extract_mv_grid(nal_units: &[NalUnit], sps: &Sps) -> Result<MVGrid, BitvueError> {
    let pic = walk_picture(nal_units, sps)?;
    let modes = pic
        .mbs
        .iter()
        .map(|mb| match mb {
            None => BlockMode::None,
            Some(mb) if mb.mb_type.is_intra() => BlockMode::Intra,
            Some(mb) if mb.skip => BlockMode::Skip,
            Some(_) => BlockMode::Inter,
        })
        .collect::<Vec<_>>();
    let missing = vec![CoreMV::MISSING; modes.len()];
    Ok(MVGrid::new(
        pic.width_mbs * 16,
        pic.height_mbs * 16,
        16,
        16,
        missing.clone(),
        missing,
        Some(modes),
    ))
}

/// Extract Prediction Mode Grid from H.264 bitstream.
///
/// Returns a flat grid (one entry per 16×16 macroblock) with mode values, `None` for a
/// macroblock the walk did not read:
///   0 = Intra (I4×4, I16×16, IPCM)
///   1 = Inter (P/B non-skip)
///   2 = Skip  (P_Skip, B_Skip)
pub fn extract_prediction_mode_grid(nal_units: &[NalUnit], sps: &Sps) -> U8GridResult {
    let pic = walk_picture(nal_units, sps)?;
    let modes = pic
        .mbs
        .iter()
        .map(|mb| {
            mb.as_ref().map(|mb| {
                if mb.mb_type.is_skip() {
                    2u8
                } else if mb.mb_type.is_intra() {
                    0u8
                } else {
                    1u8
                }
            })
        })
        .collect();
    Ok((pic.width_mbs * 16, pic.height_mbs * 16, 16, 16, modes))
}

/// Extract Partition Grid from H.264 bitstream: one block per macroblock the walk read, none
/// where it read nothing.
pub fn extract_partition_grid(
    nal_units: &[NalUnit],
    sps: &Sps,
) -> Result<PartitionGrid, BitvueError> {
    let pic = walk_picture(nal_units, sps)?;
    let mut grid = PartitionGrid::new(pic.width_mbs * 16, pic.height_mbs * 16, 16);
    for mb in pic.mbs.iter().flatten() {
        grid.add_block(PartitionBlock::new(
            mb.x,
            mb.y,
            16,
            16,
            mb.mb_type.to_partition_type(),
            0,
        ));
    }
    Ok(grid)
}

/// The number of an MbType in the MB type grid.
fn mb_type_index(mb_type: MbType) -> u8 {
    match mb_type {
        MbType::I4x4 => 0,
        MbType::I16x16 => 1,
        MbType::IPCM => 2,
        MbType::PLuma => 3,
        MbType::P8x8 => 4,
        MbType::BDirect => 5,
        MbType::B16x16 => 6,
        MbType::B16x8 => 7,
        MbType::B8x16 => 8,
        MbType::B8x8 => 9,
        MbType::PSkip => 10,
        MbType::BSkip => 11,
    }
}

/// Extract MB Type Grid from H.264 bitstream
///
/// Returns a 16×16 macroblock-resolution grid where each cell contains the
/// numeric index of the MbType enum value (or None for a macroblock the walk did not read):
///   I4x4=0, I16x16=1, IPCM=2, PLuma=3, P8x8=4, BDirect=5,
///   B16x16=6, B16x8=7, B8x16=8, B8x8=9, PSkip=10, BSkip=11
pub fn extract_mb_type_grid(nal_units: &[NalUnit], sps: &Sps) -> U8GridResult {
    let pic = walk_picture(nal_units, sps)?;
    let types = pic
        .mbs
        .iter()
        .map(|mb| mb.as_ref().map(|mb| mb_type_index(mb.mb_type)))
        .collect();
    Ok((pic.width_mbs * 16, pic.height_mbs * 16, 16, 16, types))
}

/// Extract Reference Index Grid from H.264 bitstream
///
/// Returns a 16×16 macroblock-resolution grid with the L0 and L1 reference index of the first
/// partition per macroblock. `None` means the macroblock does not use the list, its reference
/// comes from direct prediction (B_Skip, B_Direct), or the walk did not read it: the MB type
/// grid tells these apart.
pub fn extract_ref_idx_grid(nal_units: &[NalUnit], sps: &Sps) -> I8DualGridResult {
    let pic = walk_picture(nal_units, sps)?;
    let (l0, l1) = pic
        .mbs
        .iter()
        .map(|mb| match mb {
            Some(mb) => (mb.ref_idx_l0, mb.ref_idx_l1),
            None => (None, None),
        })
        .unzip();
    Ok((pic.width_mbs * 16, pic.height_mbs * 16, 16, 16, l0, l1))
}
