//! AV1 Advanced Features Extraction
//!
//! This module provides extraction functions for AV1-specific advanced features:
//! - CDEF (Constrained Directional Enhancement Filter)
//! - Loop Restoration
//! - Film Grain synthesis
//! - Super Resolution

use crate::frame_header::{
    CdefStrengths, FrameHeader, LoopRestorationType as FrameLoopRestorationType,
};
use crate::tile::CodingUnit;
use serde::{Deserialize, Serialize};

/// CDEF (Constrained Directional Enhancement Filter, spec 7.15) data for a frame: the frame
/// header's parameters and, when the frame's tile data was decoded, which strength set each 8x8
/// block is filtered with.
///
/// What is not here: the per-8x8 filter direction and variance (spec 7.15.2) and the
/// variance-adjusted luma primary strength (7.15.1 step 5). They are computed from the
/// reconstructed, deblocked pixels before CDEF, which this crate does not reconstruct.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CdefData {
    /// Frame dimensions (the coded size CDEF runs on: before super-resolution upscaling)
    pub width: u32,
    pub height: u32,
    /// `CdefDamping` (spec 5.9.19), luma; chroma uses one less
    pub damping: u8,
    /// `cdef_bits`: `cdef_idx` is this many bits, selecting one of `1 << cdef_bits` strength sets
    pub cdef_bits: u8,
    /// The frame header's strength sets in `cdef_idx` order
    pub strengths: Vec<CdefStrengths>,
    /// The 8x8 blocks whose four 4x4 units were all decoded, raster order. Empty when the tile
    /// data was not decoded; blocks of superblocks the decode did not reach are left out.
    pub blocks: Vec<CdefBlock>,
}

/// One 8x8 block of the CDEF process (spec 7.15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CdefBlock {
    /// Block position (top-left, luma pixels)
    pub x: u32,
    pub y: u32,
    /// Always 8
    pub size: u32,
    /// `cdef_idx` of the 64x64 unit holding the block (spec 5.11.56): an index into
    /// [`CdefData::strengths`], or `-1` when no non-skip block of the unit coded one
    pub cdef_idx: i8,
    /// All four 4x4 units of the block are `skip` (spec 7.15.1): the block is not filtered even
    /// when its unit has a `cdef_idx`
    pub skip: bool,
}

impl CdefBlock {
    /// Whether spec 7.15.1 filters this block (it may still be a no-op when its strength set is
    /// all zero).
    pub fn filtered(&self) -> bool {
        self.cdef_idx >= 0 && !self.skip
    }
}

/// Loop Restoration data for a frame
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoopRestorationData {
    /// Frame dimensions
    pub width: u32,
    pub height: u32,
    /// Y restoration type
    pub y_restoration_type: LoopRestorationType,
    /// U restoration type
    pub u_restoration_type: LoopRestorationType,
    /// V restoration type
    pub v_restoration_type: LoopRestorationType,
    /// Restoration unit size
    pub unit_size: u32,
    /// Restoration units
    pub units: Vec<RestorationUnit>,
}

/// Loop restoration type (re-exported from frame_header for serialization)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoopRestorationType {
    None = 0,
    Wiener = 1,
    SgrProj = 2,
    Switchable = 3,
}

impl From<FrameLoopRestorationType> for LoopRestorationType {
    fn from(t: FrameLoopRestorationType) -> Self {
        match t {
            FrameLoopRestorationType::None => Self::None,
            FrameLoopRestorationType::Wiener => Self::Wiener,
            FrameLoopRestorationType::SgrProj => Self::SgrProj,
            FrameLoopRestorationType::Switchable => Self::Switchable,
        }
    }
}

/// Restoration unit data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestorationUnit {
    /// Unit X position
    pub x: u32,
    /// Unit Y position
    pub y: u32,
    /// Unit size
    pub size: u32,
    /// Restoration type
    pub restoration_type: LoopRestorationType,
    /// Filter data (if Wiener or SgrProj)
    pub filter_data: Option<Vec<i16>>,
}

/// Film Grain parameters
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilmGrainData {
    /// Film grain enabled
    pub enabled: bool,
    /// Film grain update offset
    pub update_offset: u8,
    /// Film grain seed
    pub seed: u64,
    /// Scaling shift value
    pub scaling_shift: u8,
    /// AR coefficients luma
    pub ar_coeff_lag: u8,
    /// AR coefficients luma
    pub ar_coeffs_y: Vec<i8>,
    /// AR coefficients chroma
    pub ar_coeffs_uv: Vec<i8>,
    /// AR coefficients shift
    pub ar_coeff_shift: u8,
    /// Grain scale shift
    pub grain_scale_shift: u8,
    /// Chroma scaling from luma
    pub chroma_scaling_from_luma: bool,
    /// Overlap flag
    pub overlap: bool,
    /// Clip to restricted range
    pub clip_to_restricted_range: bool,
}

/// Super Resolution data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuperResolutionData {
    /// Super resolution enabled
    pub enabled: bool,
    /// Scale factor (denominator)
    pub scale_denominator: u8,
    /// Upscaled width
    pub upscaled_width: u32,
    /// Upscaled height
    pub upscaled_height: u32,
}

/// CDEF data of a frame: `None` when the frame header codes no `cdef_params` (spec 5.9.19: CDEF
/// off in the sequence, `CodedLossless` or `allow_intrabc`), so no block is filtered.
///
/// `units`: the frame's decoded coding units, which carry each 64x64 unit's `cdef_idx` and each
/// block's `skip`; `None` (tile data not decoded) leaves [`CdefData::blocks`] empty.
pub fn extract_cdef_data(
    frame_header: &FrameHeader,
    units: Option<&[CodingUnit]>,
) -> Option<CdefData> {
    if !frame_header.cdef_damping.enabled {
        return None;
    }
    let (width, height) = (frame_header.width, frame_header.height);
    Some(CdefData {
        width,
        height,
        damping: frame_header.cdef_damping.damping,
        cdef_bits: frame_header.cdef_damping.bits,
        strengths: frame_header.cdef_damping.strengths.clone(),
        blocks: units.map_or_else(Vec::new, |units| cdef_blocks(width, height, units)),
    })
}

/// The 8x8 blocks of a `width` x `height` frame (spec 7.15: `MiRows` x `MiCols` in steps of two
/// 4x4 units) with their `cdef_idx` and `skip`, from the coding units that cover them. A block
/// any of whose 4x4 units no coding unit covers (the decode stopped before its superblock) is
/// left out. A frame beyond the decode limit has no units, so no blocks.
pub fn cdef_blocks(width: u32, height: u32, units: &[CodingUnit]) -> Vec<CdefBlock> {
    if units.is_empty()
        || u64::from(width) * u64::from(height) > crate::overlay_extraction::MAX_FRAME_LUMA_SAMPLES
    {
        return Vec::new();
    }
    let (cols8, rows8) = (width.div_ceil(8) as usize, height.div_ceil(8) as usize);
    let (mi_cols, mi_rows) = (cols8 * 2, rows8 * 2);
    // Per 4x4 unit: (skip, cdef_idx) of the coding unit covering it.
    let mut grid: Vec<Option<(bool, i8)>> = vec![None; mi_cols * mi_rows];
    for cu in units {
        let (c0, r0) = ((cu.x / 4) as usize, (cu.y / 4) as usize);
        let c1 = ((cu.x + cu.width).div_ceil(4) as usize).min(mi_cols);
        let r1 = ((cu.y + cu.height).div_ceil(4) as usize).min(mi_rows);
        for r in r0..r1 {
            for cell in &mut grid[r * mi_cols + c0.min(c1)..r * mi_cols + c1] {
                *cell = Some((cu.skip, cu.cdef_idx));
            }
        }
    }
    let mut blocks = Vec::with_capacity(cols8 * rows8);
    for r8 in 0..rows8 {
        for c8 in 0..cols8 {
            let at = |dr: usize, dc: usize| grid[(r8 * 2 + dr) * mi_cols + c8 * 2 + dc];
            let (Some(a), Some(b), Some(c), Some(d)) = (at(0, 0), at(0, 1), at(1, 0), at(1, 1))
            else {
                continue;
            };
            blocks.push(CdefBlock {
                x: c8 as u32 * 8,
                y: r8 as u32 * 8,
                size: 8,
                // One 64x64 unit holds all four, and its blocks share its value.
                cdef_idx: a.1,
                skip: a.0 && b.0 && c.0 && d.0,
            });
        }
    }
    blocks
}

/// Extract loop restoration data from frame header
pub fn extract_loop_restoration_data(frame_header: &FrameHeader) -> Option<LoopRestorationData> {
    if !frame_header.loop_restoration.enabled {
        return None;
    }

    let width = frame_header.width;
    let height = frame_header.height;
    let unit_size = frame_header.loop_restoration.unit_size;
    // The parser only produces 64/128/256; a hand-built header with 0 has no units to lay out
    // (div_ceil by zero panicked, #230).
    if unit_size == 0 {
        return None;
    }

    let grid_w = width.div_ceil(unit_size);
    let grid_h = height.div_ceil(unit_size);

    // Use frame-level restoration type for all units (per-unit type requires tile decoding)
    let y_type: LoopRestorationType = frame_header.loop_restoration.y_type.into();
    let units: Vec<RestorationUnit> = (0..grid_h)
        .flat_map(|y| {
            (0..grid_w).map(move |x| RestorationUnit {
                x: x * unit_size,
                y: y * unit_size,
                size: unit_size,
                restoration_type: y_type,
                filter_data: None, // filter coefficients require tile decoding
            })
        })
        .collect();

    Some(LoopRestorationData {
        width,
        height,
        y_restoration_type: frame_header.loop_restoration.y_type.into(),
        u_restoration_type: frame_header.loop_restoration.u_type.into(),
        v_restoration_type: frame_header.loop_restoration.v_type.into(),
        unit_size,
        units,
    })
}

/// Extract film grain data from frame header
pub fn extract_film_grain_data(frame_header: &FrameHeader) -> Option<FilmGrainData> {
    if !frame_header.film_grain.enabled {
        return None;
    }

    Some(FilmGrainData {
        enabled: true,
        update_offset: frame_header.film_grain.update_offset,
        seed: frame_header.film_grain.seed,
        scaling_shift: frame_header.film_grain.scaling_shift,
        ar_coeff_lag: frame_header.film_grain.ar_coeff_lag,
        ar_coeffs_y: frame_header.film_grain.ar_coeffs_y.clone(),
        ar_coeffs_uv: frame_header.film_grain.ar_coeffs_uv.clone(),
        ar_coeff_shift: frame_header.film_grain.ar_coeff_shift,
        grain_scale_shift: frame_header.film_grain.grain_scale_shift,
        chroma_scaling_from_luma: frame_header.film_grain.chroma_scaling_from_luma,
        overlap: frame_header.film_grain.overlap,
        clip_to_restricted_range: frame_header.film_grain.clip_to_restricted_range,
    })
}

/// Extract super resolution data from frame header
pub fn extract_super_resolution_data(frame_header: &FrameHeader) -> Option<SuperResolutionData> {
    if !frame_header.super_resolution.enabled {
        return None;
    }

    Some(SuperResolutionData {
        enabled: true,
        scale_denominator: frame_header.super_resolution.scale_denominator,
        upscaled_width: frame_header.upscaled_width,
        upscaled_height: frame_header.upscaled_height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_header::{
        parse_frame_header_basic, CdefInfo, FilmGrainInfo, LoopRestorationInfo, SuperResolutionInfo,
    };

    /// A header with every tool off: `show_existing_frame` is the one parse that needs no payload.
    fn base() -> FrameHeader {
        parse_frame_header_basic(&[0b1000_0000]).unwrap()
    }

    fn with_size(width: u32, height: u32) -> FrameHeader {
        FrameHeader {
            width,
            height,
            ..base()
        }
    }

    // ---- CDEF ----

    fn set(i: u8) -> CdefStrengths {
        CdefStrengths {
            y_primary: i,
            y_secondary: [0, 1, 2, 4][usize::from(i) % 4],
            uv_primary: 15 - i,
            uv_secondary: [4, 2, 1, 0][usize::from(i) % 4],
        }
    }

    fn cdef_header(width: u32, height: u32, bits: u8) -> FrameHeader {
        let strengths: Vec<CdefStrengths> = (0..1u8 << bits).map(set).collect();
        FrameHeader {
            cdef_damping: CdefInfo {
                enabled: true,
                damping: 5,
                y_primary_strength: strengths[0].y_primary,
                y_secondary_strength: strengths[0].y_secondary,
                uv_primary_strength: strengths[0].uv_primary,
                uv_secondary_strength: strengths[0].uv_secondary,
                bits,
                strengths,
            },
            ..with_size(width, height)
        }
    }

    fn unit(x: u32, y: u32, w: u32, h: u32, skip: bool, cdef_idx: i8) -> CodingUnit {
        CodingUnit {
            skip,
            cdef_idx,
            ..CodingUnit::new(x, y, w, h)
        }
    }

    #[test]
    fn cdef_is_absent_when_disabled_whatever_else_the_header_says() {
        let header = FrameHeader {
            cdef_damping: CdefInfo {
                enabled: false,
                ..cdef_header(64, 64, 2).cdef_damping
            },
            ..cdef_header(64, 64, 2)
        };
        let units = [unit(0, 0, 64, 64, false, 1)];
        assert!(extract_cdef_data(&header, Some(&units)).is_none());
        assert!(extract_cdef_data(&header, None).is_none());
        assert!(extract_cdef_data(&base(), None).is_none());
    }

    #[test]
    fn cdef_reports_the_frame_level_values_and_every_strength_set() {
        for bits in 0..=3u8 {
            let data = extract_cdef_data(&cdef_header(64, 32, bits), None).unwrap();
            assert_eq!((data.width, data.height), (64, 32));
            assert_eq!(data.damping, 5);
            // #230: it was always 3
            assert_eq!(data.cdef_bits, bits);
            let expected: Vec<CdefStrengths> = (0..1u8 << bits).map(set).collect();
            assert_eq!(data.strengths, expected, "bits {bits}");
        }
    }

    /// Without decoded units there is nothing to say per block: no placeholder blocks (#983:
    /// they used to be direction 0 and the frame's first strength everywhere).
    #[test]
    fn without_decoded_units_there_are_no_blocks() {
        let data = extract_cdef_data(&cdef_header(320, 240, 1), None).unwrap();
        assert!(data.blocks.is_empty());
        let data = extract_cdef_data(&cdef_header(320, 240, 1), Some(&[])).unwrap();
        assert!(data.blocks.is_empty());
    }

    #[test]
    fn cdef_blocks_tile_the_frame_in_8x8_raster_order_with_their_units_value() {
        let units = [unit(0, 0, 64, 64, false, 2)];
        let data = extract_cdef_data(&cdef_header(24, 16, 2), Some(&units)).unwrap();
        let positions: Vec<(u32, u32)> = data.blocks.iter().map(|b| (b.x, b.y)).collect();
        assert_eq!(
            positions,
            vec![(0, 0), (8, 0), (16, 0), (0, 8), (8, 8), (16, 8)]
        );
        for block in &data.blocks {
            assert_eq!((block.size, block.cdef_idx, block.skip), (8, 2, false));
            assert!(block.filtered());
        }
    }

    /// Spec 7.15.1: an 8x8 block is skipped only when all four of its 4x4 units are.
    #[test]
    fn an_8x8_block_is_skipped_only_when_all_four_4x4_units_are() {
        for non_skip in 0..=4usize {
            let corners = [(0, 0), (4, 0), (0, 4), (4, 4)];
            let units: Vec<CodingUnit> = corners
                .iter()
                .enumerate()
                .map(|(i, &(x, y))| unit(x, y, 4, 4, i != non_skip, 0))
                .collect();
            let blocks = cdef_blocks(8, 8, &units);
            assert_eq!(blocks.len(), 1);
            assert_eq!(blocks[0].skip, non_skip == 4, "non-skip unit {non_skip}");
            assert_eq!(blocks[0].filtered(), non_skip != 4);
        }
        // 8x4 halves: one non-skip half is enough.
        let halves = [unit(0, 0, 8, 4, true, 1), unit(0, 4, 8, 4, false, 1)];
        assert!(!cdef_blocks(8, 8, &halves)[0].skip);
        let halves = [unit(0, 0, 4, 8, true, 1), unit(4, 0, 4, 8, true, 1)];
        assert!(cdef_blocks(8, 8, &halves)[0].skip);
    }

    #[test]
    fn filtered_needs_both_a_strength_set_and_a_non_skip_block() {
        let block = |cdef_idx, skip| CdefBlock {
            x: 0,
            y: 0,
            size: 8,
            cdef_idx,
            skip,
        };
        assert!(!block(-1, true).filtered());
        assert!(!block(-1, false).filtered());
        assert!(!block(0, true).filtered());
        assert!(block(0, false).filtered());
        assert!(block(7, false).filtered());
    }

    /// The grid is `MiCols / 2` x `MiRows / 2` 8x8 blocks: a frame edge inside a block still
    /// gives the block, and coding units reaching past the edge are clipped.
    #[test]
    fn frame_edges_that_are_not_multiples_of_8_or_64() {
        for (w, h, cols, rows) in [
            (17u32, 9u32, 3usize, 2usize),
            (8, 8, 1, 1),
            (1, 1, 1, 1),
            (65, 1, 9, 1),
            (1, 65, 1, 9),
            (130, 70, 17, 9),
        ] {
            let units: Vec<CodingUnit> = (0..h.div_ceil(64))
                .flat_map(|r| (0..w.div_ceil(64)).map(move |c| (c, r)))
                .map(|(c, r)| unit(c * 64, r * 64, 64, 64, false, ((c + r) % 4) as i8))
                .collect();
            let blocks = cdef_blocks(w, h, &units);
            assert_eq!(blocks.len(), cols * rows, "{w}x{h}");
            let last = blocks.last().unwrap();
            assert_eq!(
                (last.x, last.y),
                ((cols as u32 - 1) * 8, (rows as u32 - 1) * 8)
            );
            for b in &blocks {
                assert_eq!(
                    b.cdef_idx,
                    ((b.x / 64 + b.y / 64) % 4) as i8,
                    "{w}x{h} {b:?}"
                );
            }
        }
    }

    /// The decode stopped part-way: blocks of superblocks it never reached are unknown and left
    /// out, not reported unfiltered.
    #[test]
    fn blocks_without_a_decoded_unit_are_left_out() {
        let units = [unit(0, 0, 64, 64, false, 1)];
        let blocks = cdef_blocks(128, 64, &units);
        assert_eq!(blocks.len(), 64);
        assert!(blocks.iter().all(|b| b.x < 64));
        // A 4x4 hole inside an 8x8 block drops only that block.
        let units = [unit(0, 0, 4, 4, false, 0), unit(4, 0, 4, 8, false, 0)];
        let blocks = cdef_blocks(16, 8, &units);
        assert!(blocks.is_empty(), "{blocks:?}");
    }

    #[test]
    fn a_frame_beyond_the_decode_limit_gets_no_grid() {
        let units = [unit(0, 0, 64, 64, false, 0)];
        assert!(cdef_blocks(65536, 65536, &units).is_empty());
        let side = (crate::overlay_extraction::MAX_FRAME_LUMA_SAMPLES as f64).sqrt() as u32;
        assert!(!cdef_blocks(side, side, &units).is_empty());
        // Exactly the limit (level 6.x MaxPicSize, 8192x4352) is decoded; one row more is not.
        assert_eq!(
            8192 * 4352,
            crate::overlay_extraction::MAX_FRAME_LUMA_SAMPLES
        );
        assert_eq!(cdef_blocks(8192, 4352, &units).len(), 64);
        assert!(cdef_blocks(8192, 4353, &units).is_empty());
        assert!(cdef_blocks(0, 0, &units).is_empty());
    }

    proptest::proptest! {
        /// Against a direct transcription of spec 7.15 on a random quad-tree partition of a frame
        /// of random size: per 8x8 block, `cdef_idx[baseR][baseC]` and the four `Skips`.
        #[test]
        fn blocks_match_a_direct_transcription_of_spec_7_15(
            w in 1u32..200,
            h in 1u32..200,
            seed in proptest::prelude::any::<u64>(),
        ) {
            let mut rng = seed | 1;
            let mut next = move || {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                rng
            };
            let (mi_cols, mi_rows) = (w.div_ceil(8) * 2, h.div_ceil(8) * 2);
            let mut skips = vec![false; (mi_cols * mi_rows) as usize];
            let mut idx64 = std::collections::HashMap::new();
            let mut units = Vec::new();
            let mut stack: Vec<(u32, u32, u32)> = Vec::new();
            for r in 0..h.div_ceil(64) {
                for c in 0..w.div_ceil(64) {
                    stack.push((c * 64, r * 64, 64));
                    idx64.insert((c, r), (next() % 9) as i8 - 1);
                }
            }
            while let Some((x, y, size)) = stack.pop() {
                if x >= mi_cols * 4 || y >= mi_rows * 4 {
                    continue;
                }
                if size > 4 && next() % 3 == 0 {
                    let half = size / 2;
                    for (dx, dy) in [(0, 0), (half, 0), (0, half), (half, half)] {
                        stack.push((x + dx, y + dy, half));
                    }
                    continue;
                }
                let skip = next() % 2 == 0;
                for r in y / 4..((y + size) / 4).min(mi_rows) {
                    for c in x / 4..((x + size) / 4).min(mi_cols) {
                        skips[(r * mi_cols + c) as usize] = skip;
                    }
                }
                units.push(unit(x, y, size, size, skip, idx64[&(x / 64, y / 64)]));
            }
            let blocks = cdef_blocks(w, h, &units);
            proptest::prop_assert_eq!(blocks.len() as u32, mi_cols / 2 * (mi_rows / 2));
            let mut i = 0;
            for r in (0..mi_rows).step_by(2) {
                for c in (0..mi_cols).step_by(2) {
                    let s = |rr: u32, cc: u32| skips[(rr * mi_cols + cc) as usize];
                    let expected = CdefBlock {
                        x: c * 4,
                        y: r * 4,
                        size: 8,
                        cdef_idx: idx64[&(c / 16, r / 16)],
                        skip: s(r, c) && s(r + 1, c) && s(r, c + 1) && s(r + 1, c + 1),
                    };
                    proptest::prop_assert_eq!(blocks[i], expected);
                    i += 1;
                }
            }
        }
    }

    // ---- loop restoration ----

    fn lr_header(width: u32, height: u32, unit_size: u32) -> FrameHeader {
        use crate::frame_header::LoopRestorationType as T;
        FrameHeader {
            loop_restoration: LoopRestorationInfo {
                enabled: true,
                unit_size,
                uv_unit_size: unit_size / 2,
                y_type: T::Wiener,
                u_type: T::SgrProj,
                v_type: T::Switchable,
            },
            ..with_size(width, height)
        }
    }

    #[test]
    fn loop_restoration_is_absent_when_disabled() {
        let header = FrameHeader {
            loop_restoration: LoopRestorationInfo {
                enabled: false,
                ..lr_header(64, 64, 64).loop_restoration
            },
            ..lr_header(64, 64, 64)
        };
        assert!(extract_loop_restoration_data(&header).is_none());
        assert!(extract_loop_restoration_data(&base()).is_none());
    }

    #[test]
    fn loop_restoration_with_a_zero_unit_size_is_absent_not_a_panic() {
        // #230: width.div_ceil(0)
        assert!(extract_loop_restoration_data(&lr_header(64, 64, 0)).is_none());
        assert!(extract_loop_restoration_data(&lr_header(64, 64, 1)).is_some());
    }

    #[test]
    fn loop_restoration_keeps_each_plane_type_distinct() {
        let data = extract_loop_restoration_data(&lr_header(128, 64, 64)).unwrap();
        assert_eq!((data.width, data.height, data.unit_size), (128, 64, 64));
        assert_eq!(data.y_restoration_type, LoopRestorationType::Wiener);
        assert_eq!(data.u_restoration_type, LoopRestorationType::SgrProj);
        assert_eq!(data.v_restoration_type, LoopRestorationType::Switchable);
    }

    #[test]
    fn every_frame_restoration_type_converts_to_its_serializable_twin() {
        use crate::frame_header::LoopRestorationType as T;
        for (from, to, code) in [
            (T::None, LoopRestorationType::None, 0),
            (T::Wiener, LoopRestorationType::Wiener, 1),
            (T::SgrProj, LoopRestorationType::SgrProj, 2),
            (T::Switchable, LoopRestorationType::Switchable, 3),
        ] {
            assert_eq!(LoopRestorationType::from(from), to);
            assert_eq!(to as u8, code);
        }
    }

    #[test]
    fn restoration_units_cover_the_frame_in_raster_order_using_the_luma_type() {
        let data = extract_loop_restoration_data(&lr_header(130, 70, 64)).unwrap();
        // ceil(130/64) = 3 columns, ceil(70/64) = 2 rows.
        let positions: Vec<(u32, u32)> = data.units.iter().map(|u| (u.x, u.y)).collect();
        assert_eq!(
            positions,
            vec![(0, 0), (64, 0), (128, 0), (0, 64), (64, 64), (128, 64)]
        );
        for unit in &data.units {
            assert_eq!(unit.size, 64);
            assert_eq!(unit.restoration_type, LoopRestorationType::Wiener);
            assert!(unit.filter_data.is_none());
        }
    }

    #[test]
    fn restoration_units_use_the_frame_unit_size_for_size_and_position() {
        for unit_size in [64u32, 128, 256] {
            let data = extract_loop_restoration_data(&lr_header(300, 300, unit_size)).unwrap();
            assert_eq!(data.unit_size, unit_size);
            let expected_cols = 300u32.div_ceil(unit_size);
            assert_eq!(data.units.len() as u32, expected_cols * expected_cols);
            for (i, unit) in data.units.iter().enumerate() {
                let (col, row) = (i as u32 % expected_cols, i as u32 / expected_cols);
                assert_eq!(
                    (unit.x, unit.y, unit.size),
                    (col * unit_size, row * unit_size, unit_size),
                    "unit {i} at size {unit_size}"
                );
            }
        }
    }

    /// Current behaviour (`div_ceil` on the coded width); the spec count differs, see
    /// `restoration_units_follow_count_units_in_frame_on_the_upscaled_frame`.
    #[test]
    fn restoration_unit_grid_boundaries() {
        for (width, height, unit, expected) in [
            (64, 64, 64, 1),
            (65, 64, 64, 2),
            (64, 65, 64, 2),
            (256, 256, 256, 1),
            (257, 1, 256, 2),
            (1, 1, 64, 1),
            (0, 0, 64, 0),
            (512, 128, 128, 4),
        ] {
            let data = extract_loop_restoration_data(&lr_header(width, height, unit)).unwrap();
            assert_eq!(data.units.len(), expected, "{width}x{height} unit {unit}");
        }
    }

    /// Spec 5.11.57 `count_units_in_frame`: `Max((size + (unitSize >> 1)) / unitSize, 1)` units,
    /// the last one absorbing a remainder shorter than half a unit, laid out on the *upscaled*
    /// width (7.17). `tile::restoration::count_units` does this; the extractor uses `div_ceil`
    /// on the coded width (asserted as current behaviour in `restoration_unit_grid_boundaries`).
    #[test]
    #[ignore = "#1072"]
    fn restoration_units_follow_count_units_in_frame_on_the_upscaled_frame() {
        let spec = |size: u32, unit: u32| ((size + (unit >> 1)) / unit).max(1);
        for (width, height, unit) in [(65, 64, 64), (1800, 1000, 256), (100, 31, 64)] {
            let data = extract_loop_restoration_data(&lr_header(width, height, unit)).unwrap();
            let want = spec(width, unit) * spec(height, unit);
            assert_eq!(
                data.units.len() as u32,
                want,
                "{width}x{height} unit {unit}"
            );
        }
        // Superres: 64 coded columns upscaled to 128 are two 64-sample units, not one.
        let header = FrameHeader {
            super_resolution: SuperResolutionInfo {
                enabled: true,
                scale_denominator: 16,
            },
            upscaled_width: 128,
            ..lr_header(64, 64, 64)
        };
        let data = extract_loop_restoration_data(&header).unwrap();
        assert_eq!(data.units.len(), 2);
    }

    // ---- film grain ----

    fn grain_info() -> FilmGrainInfo {
        FilmGrainInfo {
            enabled: true,
            update_offset: 7,
            seed: 0xBEEF,
            scaling_shift: 9,
            ar_coeff_lag: 2,
            ar_coeffs_y: vec![-3, 0, 5],
            ar_coeffs_uv: vec![1, -128, 127, 4],
            ar_coeff_shift: 8,
            grain_scale_shift: 3,
            chroma_scaling_from_luma: true,
            overlap: true,
            clip_to_restricted_range: true,
            ..Default::default()
        }
    }

    #[test]
    fn film_grain_is_absent_when_disabled() {
        let header = FrameHeader {
            film_grain: FilmGrainInfo {
                enabled: false,
                ..grain_info()
            },
            ..base()
        };
        assert!(extract_film_grain_data(&header).is_none());
        assert!(extract_film_grain_data(&base()).is_none());
    }

    #[test]
    fn film_grain_copies_every_parameter_from_its_own_field() {
        let header = FrameHeader {
            film_grain: grain_info(),
            ..base()
        };
        let data = extract_film_grain_data(&header).unwrap();
        assert!(data.enabled);
        assert_eq!(data.update_offset, 7);
        assert_eq!(data.seed, 0xBEEF);
        assert_eq!(data.scaling_shift, 9);
        assert_eq!(data.ar_coeff_lag, 2);
        assert_eq!(data.ar_coeffs_y, vec![-3, 0, 5]);
        assert_eq!(data.ar_coeffs_uv, vec![1, -128, 127, 4]);
        assert_eq!(data.ar_coeff_shift, 8);
        assert_eq!(data.grain_scale_shift, 3);
        assert!(data.chroma_scaling_from_luma);
        assert!(data.overlap);
        assert!(data.clip_to_restricted_range);
    }

    #[test]
    fn film_grain_flags_are_independent_of_each_other() {
        for flag in 0..3 {
            let mut info = FilmGrainInfo {
                chroma_scaling_from_luma: false,
                overlap: false,
                clip_to_restricted_range: false,
                ..grain_info()
            };
            match flag {
                0 => info.chroma_scaling_from_luma = true,
                1 => info.overlap = true,
                _ => info.clip_to_restricted_range = true,
            }
            let header = FrameHeader {
                film_grain: info,
                ..base()
            };
            let data = extract_film_grain_data(&header).unwrap();
            assert_eq!(
                (
                    data.chroma_scaling_from_luma,
                    data.overlap,
                    data.clip_to_restricted_range
                ),
                (flag == 0, flag == 1, flag == 2),
                "flag {flag}"
            );
        }
    }

    // ---- super resolution ----

    #[test]
    fn super_resolution_is_absent_when_disabled() {
        let header = FrameHeader {
            super_resolution: SuperResolutionInfo {
                enabled: false,
                scale_denominator: 12,
            },
            upscaled_width: 200,
            upscaled_height: 100,
            ..base()
        };
        assert!(extract_super_resolution_data(&header).is_none());
        assert!(extract_super_resolution_data(&base()).is_none());
    }

    #[test]
    fn super_resolution_reports_the_denominator_and_the_upscaled_size_not_the_coded_size() {
        let header = FrameHeader {
            super_resolution: SuperResolutionInfo {
                enabled: true,
                scale_denominator: 12,
            },
            upscaled_width: 200,
            upscaled_height: 100,
            ..with_size(100, 50)
        };
        let data = extract_super_resolution_data(&header).unwrap();
        assert!(data.enabled);
        assert_eq!(data.scale_denominator, 12);
        assert_eq!((data.upscaled_width, data.upscaled_height), (200, 100));
    }

    // ---- the four extractors do not read each other's flags ----

    #[test]
    fn enabling_one_tool_does_not_enable_the_others() {
        let header = cdef_header(32, 32, 1);
        assert!(extract_cdef_data(&header, None).is_some());
        assert!(extract_loop_restoration_data(&header).is_none());
        assert!(extract_film_grain_data(&header).is_none());
        assert!(extract_super_resolution_data(&header).is_none());
    }
}
