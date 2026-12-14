//! Overlay grid extraction: the public `extract_*_grid` entry points.

use crate::nal::{NalUnit, NalUnitType};
use crate::pps::{parse_pps, Pps};
use crate::sps::Sps;
use bitvue_engine::{
    mv_overlay::{BlockMode, MVGrid, MotionVector as CoreMV},
    partition_grid::{PartitionBlock, PartitionGrid, PartitionType},
    qp_heatmap::QPGrid,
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

/// Grid width and height in macroblocks and their product, or an error when the product
/// overflows u32.
fn grid_size(sps: &Sps) -> Result<(u32, u32, usize), BitvueError> {
    let grid_w = sps.pic_width_in_mbs_minus1 + 1;
    let grid_h = sps.pic_height_in_map_units_minus1 + 1;
    let total_blocks = grid_w.checked_mul(grid_h).ok_or_else(|| {
        BitvueError::Decode(format!("Grid dimensions too large: {}x{}", grid_w, grid_h))
    })? as usize;
    Ok((grid_w, grid_h, total_blocks))
}

/// The macroblocks of every slice NAL unit of `nal_units` in stream order, read with the
/// parameter sets among them; `fallback_qp` is the QP of the macroblocks of a slice whose
/// header does not parse.
fn slice_macroblocks(nal_units: &[NalUnit], sps: &Sps, fallback_qp: i16) -> Vec<Macroblock> {
    let (sps_map, pps_map) = build_parameter_maps(nal_units);
    let mut mbs = Vec::new();
    for nal in nal_units {
        if nal.header.nal_unit_type.has_slice_header() {
            match parse_slice_macroblocks(nal, &sps_map, &pps_map, sps, fallback_qp) {
                Ok(slice) => mbs.extend(slice),
                Err(e) => abseil::vlog!(1, "Failed to parse macroblocks: {}", e),
            }
        }
    }
    mbs
}

/// One value per macroblock of the picture: `values` cut to `total_blocks` or filled up with
/// `missing`.
fn per_macroblock<T: Clone>(mut values: Vec<T>, total_blocks: usize, missing: T) -> Vec<T> {
    values.resize(total_blocks, missing);
    values
}

/// Extract QP Grid from H.264 bitstream
///
/// Parses macroblocks from slice data and extracts QP values.
pub fn extract_qp_grid(
    nal_units: &[NalUnit],
    sps: &Sps,
    base_qp: i16,
) -> Result<QPGrid, BitvueError> {
    let (grid_w, grid_h, total_blocks) = grid_size(sps)?;
    let mut qp: Vec<i16> = slice_macroblocks(nal_units, sps, base_qp)
        .iter()
        .map(|mb| mb.qp)
        .collect();
    // No macroblocks: base_qp everywhere. More than the picture holds are kept.
    if qp.is_empty() {
        qp = vec![base_qp; total_blocks];
    }
    Ok(QPGrid::new(grid_w, grid_h, 16, 16, qp, base_qp))
}

/// Extract MV Grid from H.264 bitstream
///
/// Parses macroblocks from slice data and extracts motion vectors.
pub fn extract_mv_grid(nal_units: &[NalUnit], sps: &Sps) -> Result<MVGrid, BitvueError> {
    let mb_width = (sps.pic_width_in_mbs_minus1 + 1) * 16;
    let mb_height = (sps.pic_height_in_map_units_minus1 + 1) * 16;
    let (_, _, total_blocks) = grid_size(sps)?;

    let mbs = slice_macroblocks(nal_units, sps, 26);
    let mut mv_l0 = Vec::with_capacity(total_blocks.max(mbs.len()));
    let mut mv_l1 = Vec::with_capacity(total_blocks.max(mbs.len()));
    let mut modes = Vec::with_capacity(total_blocks.max(mbs.len()));
    for mb in &mbs {
        if mb.mb_type.is_intra() {
            mv_l0.push(CoreMV::MISSING);
            mv_l1.push(CoreMV::MISSING);
            modes.push(BlockMode::Intra);
        } else {
            mv_l0.push(mb.mv_l0.map_or(CoreMV::ZERO, |mv| CoreMV::new(mv.x, mv.y)));
            mv_l1.push(
                mb.mv_l1
                    .map_or(CoreMV::MISSING, |mv| CoreMV::new(mv.x, mv.y)),
            );
            modes.push(BlockMode::Inter);
        }
    }
    // Macroblocks no slice covers: zero L0 MV, inter. MVGrid::new cuts any extra.
    if mv_l0.len() < total_blocks {
        mv_l0.resize(total_blocks, CoreMV::ZERO);
        mv_l1.resize(total_blocks, CoreMV::MISSING);
        modes.resize(total_blocks, BlockMode::Inter);
    }

    Ok(MVGrid::new(
        mb_width,
        mb_height,
        16,
        16,
        mv_l0,
        mv_l1,
        Some(modes),
    ))
}

/// Extract Prediction Mode Grid from H.264 bitstream.
///
/// Returns a flat grid (one entry per 16×16 macroblock) with mode values:
///   0 = Intra (I4×4, I16×16, IPCM)
///   1 = Inter (P/B non-skip)
///   2 = Skip  (P_Skip, B_Skip)
pub fn extract_prediction_mode_grid(nal_units: &[NalUnit], sps: &Sps) -> U8GridResult {
    let (grid_w, grid_h, total_blocks) = grid_size(sps)?;
    let modes = slice_macroblocks(nal_units, sps, 26)
        .iter()
        .map(|mb| {
            Some(if mb.mb_type.is_skip() {
                2u8 // Skip
            } else if mb.mb_type.is_intra() {
                0u8 // Intra
            } else {
                1u8 // Inter
            })
        })
        .collect();
    Ok((
        grid_w * 16,
        grid_h * 16,
        16,
        16,
        per_macroblock(modes, total_blocks, None),
    ))
}

/// Extract Partition Grid from H.264 bitstream
///
/// Parses macroblocks from slice data and creates a partition grid.
pub fn extract_partition_grid(
    nal_units: &[NalUnit],
    sps: &Sps,
) -> Result<PartitionGrid, BitvueError> {
    let pic_width_in_mbs = sps.pic_width_in_mbs_minus1 + 1;
    let pic_height_in_mbs = sps.pic_height_in_map_units_minus1 + 1;

    let mut grid = PartitionGrid::new(pic_width_in_mbs * 16, pic_height_in_mbs * 16, 16);
    for mb in &slice_macroblocks(nal_units, sps, 26) {
        grid.add_block(PartitionBlock::new(
            mb.x,
            mb.y,
            16,
            16,
            mb.mb_type.to_partition_type(),
            0,
        ));
    }

    // Fill with scaffold blocks if empty
    if grid.blocks.is_empty() {
        for mb_y in 0..pic_height_in_mbs {
            for mb_x in 0..pic_width_in_mbs {
                grid.add_block(PartitionBlock::new(
                    mb_x * 16,
                    mb_y * 16,
                    16,
                    16,
                    PartitionType::None,
                    0,
                ));
            }
        }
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
/// numeric index of the MbType enum value (or None for missing blocks):
///   I4x4=0, I16x16=1, IPCM=2, PLuma=3, P8x8=4, BDirect=5,
///   B16x16=6, B16x8=7, B8x16=8, B8x8=9, PSkip=10, BSkip=11
pub fn extract_mb_type_grid(nal_units: &[NalUnit], sps: &Sps) -> U8GridResult {
    let (grid_w, grid_h, total_blocks) = grid_size(sps)?;
    let mb_types = slice_macroblocks(nal_units, sps, 26)
        .iter()
        .map(|mb| Some(mb_type_index(mb.mb_type)))
        .collect();
    Ok((
        grid_w * 16,
        grid_h * 16,
        16,
        16,
        per_macroblock(mb_types, total_blocks, None),
    ))
}

/// Extract Reference Index Grid from H.264 bitstream
///
/// Returns a 16×16 macroblock-resolution grid with L0 and L1 reference frame
/// indices per block.  None means the macroblock is intra or the list is
/// not used.
pub fn extract_ref_idx_grid(nal_units: &[NalUnit], sps: &Sps) -> I8DualGridResult {
    let (grid_w, grid_h, total_blocks) = grid_size(sps)?;
    let (l0, l1): (Vec<_>, Vec<_>) = slice_macroblocks(nal_units, sps, 26)
        .iter()
        .map(|mb| (mb.ref_idx_l0, mb.ref_idx_l1))
        .unzip();
    Ok((
        grid_w * 16,
        grid_h * 16,
        16,
        16,
        per_macroblock(l0, total_blocks, None),
        per_macroblock(l1, total_blocks, None),
    ))
}
