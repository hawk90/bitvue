//! Superblock Parsing
//!
//! Per AV1 Specification Section 5.11.5 (Decode Block)
//!
//! Combines partition tree and coding unit parsing to extract
//! complete block-level information including motion vectors.
//!
//! ## Parsing Flow
//!
//! 1. Parse partition tree (recursive block splitting)
//! 2. For each leaf block, parse coding unit
//! 3. Extract motion vectors from INTER blocks
//! 4. Build MVGrid for visualization

use crate::tile::{
    parse_coding_unit, BlockRect, BlockSize, CodingUnit, FrameCodingParams, MotionVector,
    PartitionNode, PartitionType, SuperblockCtx, TileState,
};
use bitvue_engine::{BitvueError, Result};
use serde::{Deserialize, Serialize};

/// Superblock data (partition tree + coding units)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Superblock {
    /// Superblock position (top-left corner) in pixels
    pub x: u32,
    pub y: u32,
    /// Superblock size in pixels (64 or 128)
    pub size: u32,

    /// Partition tree
    pub partition: PartitionNode,

    /// Coding units (one per leaf block)
    pub coding_units: Vec<CodingUnit>,
}

impl Superblock {
    /// Create new superblock
    pub fn new(x: u32, y: u32, size: u32, partition: PartitionNode) -> Self {
        Self {
            x,
            y,
            size,
            partition,
            coding_units: Vec::new(),
        }
    }

    /// Get all motion vectors from INTER blocks
    pub fn motion_vectors(&self) -> Vec<(u32, u32, u32, u32, MotionVector)> {
        let mut mvs = Vec::new();

        for cu in &self.coding_units {
            if cu.is_inter() {
                tracing::debug!(
                    "INTER CU at ({}, {}) {}x{}, MV: ({}, {})",
                    cu.x,
                    cu.y,
                    cu.width,
                    cu.height,
                    cu.mv[0].x,
                    cu.mv[0].y
                );
                // Include all MVs, even zero (zero MV is valid - means no motion)
                mvs.push((cu.x, cu.y, cu.width, cu.height, cu.mv[0]));
            }
        }

        mvs
    }
}

/// Parse superblock (partition tree + coding units)
///
/// # Arguments
///
/// * `state` - The tile's shared mutable state (symbol decoder, MV predictor context, entropy-
///   context tracker -- see [`TileState`]). Callers looping over superblock rows should call
///   `state.tile_ctx.start_superblock_row()` at the start of each row.
/// * `x`, `y` - Superblock position in pixels
/// * `sb_size` - Superblock size (64 or 128)
/// * `frame` - Frame-level, read-only flags (see [`FrameCodingParams`]); `frame.mi_rows`/
///   `mi_cols` must be the real frame extent, not the superblock-rounded one
/// * `current_qp` - Current quantization parameter value
///
/// # Returns
///
/// Parsed superblock with partition tree and coding units, plus final QP value
pub fn parse_superblock(
    state: &mut TileState<'_>,
    x: u32,
    y: u32,
    sb_size: u32,
    frame: &FrameCodingParams,
    current_qp: i16,
) -> Result<(Superblock, i16)> {
    // Convert superblock size to BlockSize
    let block_size = match sb_size {
        64 => BlockSize::Block64x64,
        128 => BlockSize::Block128x128,
        _ => BlockSize::Block64x64, // Default
    };

    // Per-superblock state (including `cdef_idx()`'s "already read" tracker, spec 5.11.56) is
    // created fresh for every superblock, mirroring dav1d's `cur_sb_cdef_idx_ptr`.
    let mut sb_ctx = SuperblockCtx::new(x, y, sb_size);

    // Loop-restoration coefficients of the units starting in this superblock come first, before
    // the first partition symbol (spec 5.11.2 `decode_tile`: `read_lr` precedes `decode_partition`).
    crate::tile::restoration::read_superblock_restoration(
        &mut state.decoder,
        &frame.restoration,
        &mut state.tile_ctx.restoration_refs,
        x,
        y,
        sb_size,
    )?;

    // Walk the partition tree, decoding each block the moment its partition is known. Spec 5.11.4
    // interleaves the two: `decode_partition` reads a `partition` symbol and, at every leaf,
    // immediately calls `decode_block` (skip, modes, residual, ...) before the next partition
    // symbol. Reading the whole tree first and the blocks afterwards (as this function used to)
    // puts every block's symbols after all of the superblock's partition symbols, which is wrong
    // for any superblock with more than one leaf.
    //
    // `None` (superblock origin fully outside the frame) can't happen for a real caller:
    // superblock loops enumerate `sb_x < sb_cols = frame_width.div_ceil(sb_size)`, which
    // guarantees every superblock's pixel origin is `< frame_width`/`frame_height` -- fall back to
    // an empty superblock defensively rather than panic if that invariant is ever violated.
    let is_422 = frame.tx_type_flags.subsampling_x && !frame.tx_type_flags.subsampling_y;
    let mut coding_units: Vec<CodingUnit> = Vec::new();
    let mut final_qp = current_qp;
    let partition = crate::tile::partition::parse_partition_recursive(
        state,
        x,
        y,
        block_size,
        frame.mi_rows,
        frame.mi_cols,
        0, // depth
        &mut |state, leaf, origin| {
            // Checked before the first leaf reads anything, so the stream stops at the
            // partition symbol, where dav1d stops.
            if is_422 && origin.partition.splits_vertically() {
                return Err(BitvueError::InvalidData(format!(
                    "partition {:?} at ({}, {}) in a 4:2:2 frame: its chroma block has no AV1 \
                     block size",
                    origin.partition, leaf.x, leaf.y
                )));
            }
            let rect = BlockRect {
                x: leaf.x,
                y: leaf.y,
                width: leaf.size.width(),
                height: leaf.size.height(),
            };
            let (mut cu, new_qp) = parse_coding_unit(state, &mut sb_ctx, rect, frame, final_qp)?;
            let area = crate::tile::partition::clipped_area(
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                frame.mi_rows,
                frame.mi_cols,
            );
            cu.partition_bits = state.decoder.partition_density.bits_per_px * area;
            cu.partition_symbols = state.decoder.partition_density.symbols_per_px * area;
            cu.partition = origin.partition;
            cu.partition_depth = origin.depth;
            final_qp = new_qp;
            coding_units.push(cu);
            Ok(())
        },
    )?
    .unwrap_or_else(|| PartitionNode::new(x, y, block_size, PartitionType::None));

    // `cdef_idx` is only final once the superblock is: the first non-skip block of a 64x64 unit
    // codes it, which may come after skip blocks of the same unit.
    for cu in &mut coding_units {
        cu.cdef_idx = sb_ctx.cdef_idx[cdef_unit_of(&sb_ctx, cu.x, cu.y)];
    }
    let mut sb = Superblock::new(x, y, sb_size, partition);
    sb.coding_units = coding_units;

    tracing::debug!(
        "Parsed superblock with {} coding units (QP: {} -> {})",
        sb.coding_units.len(),
        current_qp,
        final_qp
    );
    let inter_count = sb.coding_units.iter().filter(|cu| cu.is_inter()).count();
    let intra_count = sb.coding_units.iter().filter(|cu| !cu.is_inter()).count();
    tracing::debug!("  INTER: {}, INTRA: {}", inter_count, intra_count);

    Ok((sb, final_qp))
}

/// Which of `sb.cdef_idx`'s slots holds the 64x64 unit at pixel `(x, y)`: the 2x2 grid of a
/// 128x128 superblock in raster order, slot `0` for a 64x64 one (the addressing of
/// `read_cdef_idx`).
fn cdef_unit_of(sb: &SuperblockCtx, x: u32, y: u32) -> usize {
    if sb.size4 == 32 {
        let (dx, dy) = ((x / 4).saturating_sub(sb.x4), (y / 4).saturating_sub(sb.y4));
        usize::from(dx >= 16) + 2 * usize::from(dy >= 16)
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tile::PartitionType;
    use crate::tile::PredictionMode;

    #[test]
    fn test_superblock_new() {
        let partition = PartitionNode::new(0, 0, BlockSize::Block64x64, PartitionType::None);
        let sb = Superblock::new(0, 0, 64, partition);

        assert_eq!(sb.x, 0);
        assert_eq!(sb.y, 0);
        assert_eq!(sb.size, 64);
        assert_eq!(sb.coding_units.len(), 0);
    }

    #[test]
    fn test_superblock_motion_vectors() {
        let partition = PartitionNode::new(0, 0, BlockSize::Block64x64, PartitionType::None);
        let mut sb = Superblock::new(0, 0, 64, partition);

        // Add INTRA block (no MV)
        let mut cu_intra = CodingUnit::new(0, 0, 64, 64);
        cu_intra.mode = PredictionMode::DcPred;
        sb.coding_units.push(cu_intra);

        // Add INTER block with MV
        let mut cu_inter = CodingUnit::new(64, 0, 64, 64);
        cu_inter.mode = PredictionMode::NewMv;
        cu_inter.ref_frames[0] = crate::tile::RefFrame::Last;
        cu_inter.mv[0] = MotionVector::new(16, -8);
        sb.coding_units.push(cu_inter);

        let mvs = sb.motion_vectors();
        assert_eq!(mvs.len(), 1);
        assert_eq!(mvs[0], (64, 0, 64, 64, MotionVector::new(16, -8)));
    }

    /// Every 4x4 position of a 128x128 superblock finds its 64x64 CDEF unit the way
    /// `read_cdef_idx` addresses it (`x4 & 16`, `y4 & 16` -> raster slot); a 64x64 superblock
    /// has only slot 0.
    #[test]
    fn cdef_units_are_the_2x2_raster_of_a_128_superblock() {
        for (sx, sy) in [(0, 0), (128, 0), (0, 256), (384, 512)] {
            let sb = SuperblockCtx::new(sx, sy, 128);
            for y in (sy..sy + 128).step_by(4) {
                for x in (sx..sx + 128).step_by(4) {
                    let want = (((x / 4) & 16) >> 4) + (((y / 4) & 16) >> 3);
                    assert_eq!(cdef_unit_of(&sb, x, y), want as usize, "({x}, {y})");
                }
            }
            let sb = SuperblockCtx::new(sx, sy, 64);
            for (x, y) in [(sx, sy), (sx + 60, sy + 60), (sx + 32, sy)] {
                assert_eq!(cdef_unit_of(&sb, x, y), 0);
            }
        }
    }

    /// The pseudo-random superblocks of `crate::tile`'s tests, with the frame flags of
    /// `FrameCodingParams::for_tests` at the superblock's own size (all inside the frame).
    fn parse_noise(seed: u64, sb_size: u32) -> Option<(Superblock, u64, f64)> {
        parse_noise_with(seed, sb_size, |_| {})
    }

    /// `parse_noise` with the frame flags changed by `adjust` first.
    fn parse_noise_with(
        seed: u64,
        sb_size: u32,
        adjust: impl FnOnce(&mut FrameCodingParams),
    ) -> Option<(Superblock, u64, f64)> {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let data: Vec<u8> = (0..512)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8
            })
            .collect();
        let mut frame = FrameCodingParams::for_tests();
        frame.mi_rows = sb_size / 4;
        frame.mi_cols = sb_size / 4;
        adjust(&mut frame);
        let mut state = TileState {
            decoder: crate::SymbolDecoder::new(&data).unwrap(),
            tile_ctx: crate::tile::TileContext::new(sb_size / 4, sb_size / 4),
        };
        let start = state.decoder.decoder.bit_position();
        let (sb, _) = parse_superblock(&mut state, 0, 0, sb_size, &frame, 100).ok()?;
        let consumed = state.decoder.decoder.bit_position() - start;
        Some((sb, state.decoder.decoder.count, consumed))
    }

    /// `decode_partition` calls that read a symbol, from the finished tree: the root and every
    /// `Split` child, 8x8 and up (all inside the frame here, so none is a forced split).
    fn partition_symbols(node: &PartitionNode) -> usize {
        let own = usize::from(node.size.width() >= 8);
        if node.partition == PartitionType::Split {
            own + node.children.iter().map(partition_symbols).sum::<usize>()
        } else {
            own
        }
    }

    fn has_4x4(node: &PartitionNode) -> bool {
        node.size == BlockSize::Block4x4 || node.children.iter().any(has_4x4)
    }

    #[test]
    fn leaves_share_out_exactly_the_partition_symbols_and_bits() {
        share_out_partition_cost(false);
    }

    #[test]
    #[ignore = "#1097: a 4x4 partition node counts a phantom symbol"]
    fn leaves_share_out_exactly_the_partition_symbols_even_with_4x4_blocks() {
        share_out_partition_cost(true);
    }

    /// Each partition symbol's cost is spread over the pixels of the node that read it, so a
    /// superblock's leaves add up to exactly the superblock's partition symbols, and to fewer
    /// bits than the superblock consumed in all. `exact`: also compare superblocks with 4x4
    /// blocks.
    fn share_out_partition_cost(exact: bool) {
        let (mut parsed, mut compared, mut symbols, mut bits) = (0, 0, 0.0, 0.0);
        let mut roots = std::collections::BTreeSet::new();
        for sb_size in [64, 128] {
            for seed in 0..40u64 {
                let Some((sb, _, consumed)) = parse_noise(seed, sb_size) else {
                    continue;
                };
                assert_eq!(sb.partition.size.width(), sb_size, "superblock size");
                roots.insert(sb.partition.size.width());
                let got: f64 = sb.coding_units.iter().map(|cu| cu.partition_symbols).sum();
                let want = partition_symbols(&sb.partition) as f64;
                // A 4x4 node is charged a symbol it does not read (#1097): exact only without one.
                if exact || !has_4x4(&sb.partition) {
                    assert!((got - want).abs() < 1e-6, "seed {seed}: {got} vs {want}");
                    compared += 1;
                }
                let got_bits: f64 = sb.coding_units.iter().map(|cu| cu.partition_bits).sum();
                assert!(
                    got_bits <= consumed,
                    "seed {seed}: {got_bits} of {consumed} bits"
                );
                parsed += 1;
                symbols += want;
                bits += got_bits;
            }
        }
        assert!(parsed > 40, "only {parsed} superblocks parsed");
        assert!(compared > 10, "only {compared} superblocks compared");
        assert_eq!(roots.len(), 2, "{roots:?}");
        // A partition symbol costs well over a tenth of a bit on average.
        assert!(bits > symbols * 0.1, "{bits} bits for {symbols} symbols");
    }

    fn has_vertical_split(node: &PartitionNode) -> bool {
        (node.size.width() >= 8 && node.partition.splits_vertically())
            || node.children.iter().any(has_vertical_split)
    }

    /// A 4:2:2 frame has no chroma block size for a sub-block taller than wide, so the parse
    /// stops at the first `Vert`/`Vert4`/`VertA`/`VertB` (as dav1d does) instead of decoding
    /// a 4x32 chroma transform, which has no scan table (a fuzzer-found panic). The 4:2:0 parse
    /// of the same noise does reach such partitions, so the 4:2:2 one is held to something.
    #[test]
    fn a_4_2_2_frame_stops_at_a_vertical_partition() {
        let (mut vertical_420, mut parsed_422) = (0, 0);
        for sb_size in [64, 128] {
            for seed in 0..200u64 {
                if let Some((sb, _, _)) = parse_noise(seed, sb_size) {
                    vertical_420 += usize::from(has_vertical_split(&sb.partition));
                }
                let as_422 = |frame: &mut FrameCodingParams| {
                    frame.tx_type_flags.subsampling_x = true;
                    frame.tx_type_flags.subsampling_y = false;
                };
                if let Some((sb, _, _)) = parse_noise_with(seed, sb_size, as_422) {
                    parsed_422 += 1;
                    assert!(
                        !has_vertical_split(&sb.partition),
                        "seed {seed}, {sb_size}: a 4:2:2 superblock kept a vertical partition"
                    );
                }
            }
        }
        assert!(
            vertical_420 > 0,
            "the noise never reaches a vertical partition"
        );
        assert!(parsed_422 > 0, "no 4:2:2 superblock parsed at all");
    }
}
