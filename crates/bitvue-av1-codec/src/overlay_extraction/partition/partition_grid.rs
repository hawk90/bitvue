//! The partition grid: the coding-unit rectangles of a frame, as `PartitionGrid` blocks.

use super::super::cu_parser::parse_all_coding_units;
use super::super::parser::ParsedFrame;
use crate::tile::PartitionType as Av1Partition;
use bitvue_engine::{partition_grid::PartitionGrid, partition_grid::PartitionType, BitvueError};

/// Extract Partition Grid from AV1 bitstream data
///
/// **Current Implementation**:
/// - Attempts to parse actual partition trees from tile data
/// - Falls back to scaffold grid if parsing fails
/// - Uses SymbolDecoder for entropy decoding
///
/// # Performance
///
/// - O(n) where n = number of superblocks
/// - Falls back to O(1) scaffold if tile data unavailable
pub fn extract_partition_grid(
    obu_data: &[u8],
    _frame_index: usize,
) -> Result<PartitionGrid, BitvueError> {
    let parsed = ParsedFrame::parse(obu_data)?;

    extract_partition_grid_from_parsed(&parsed)
}

/// Extract Partition Grid from cached frame data
///
/// This is more efficient when extracting multiple overlays
/// from the same frame.
///
/// Attempts real partition parsing first, falls back to scaffold.
pub fn extract_partition_grid_from_parsed(
    parsed: &ParsedFrame,
) -> Result<PartitionGrid, BitvueError> {
    if !super::super::provenance::has_decodable_tile(parsed) {
        return Err(super::super::provenance::no_decodable_tile());
    }
    parse_partition_trees_from_tile_data(parsed)
}

/// The partition grid of a decoded frame: one block per coding unit of the canonical parse (the
/// same cached one every other extractor uses, so the grids always agree with each other).
///
/// Each block carries the partition decision that produced it (`CodingUnit::partition`: `None`
/// for a whole square, `Horz`..`Vert4` for their sub-blocks, `Split` for the 4x4 quadrants of an
/// 8x8 split) and that decision's depth (the `Split`s above it, 0 = superblock). Both used to be
/// made up: the type from the block's prediction mode (`H_PRED` -> `Horz`), the depth always 0
/// (#762).
///
/// This used to run its own parse, with a fresh MV context per superblock, smaller superblocks
/// at the frame edge, and an invented block wherever a superblock failed -- a second decoder
/// that disagreed with the real one. A frame the decode does not complete simply has no blocks
/// past that point; its provenance (`frame_provenance`) says so.
fn parse_partition_trees_from_tile_data(
    parsed: &ParsedFrame,
) -> Result<PartitionGrid, BitvueError> {
    let units = parse_all_coding_units(parsed)?;
    let mut grid = PartitionGrid::new(
        parsed.dimensions.width,
        parsed.dimensions.height,
        parsed.dimensions.sb_size,
    );
    for cu in units.iter() {
        grid.add_block(bitvue_engine::partition_grid::PartitionBlock::new(
            cu.x,
            cu.y,
            cu.width,
            cu.height,
            grid_partition_type(cu.partition),
            cu.partition_depth,
        ));
    }
    Ok(grid)
}

/// The codec-agnostic grid's partition type for an AV1 partition (same ten values, same order).
fn grid_partition_type(partition: Av1Partition) -> PartitionType {
    match partition {
        Av1Partition::None => PartitionType::None,
        Av1Partition::Horz => PartitionType::Horz,
        Av1Partition::Vert => PartitionType::Vert,
        Av1Partition::Split => PartitionType::Split,
        Av1Partition::HorzA => PartitionType::HorzA,
        Av1Partition::HorzB => PartitionType::HorzB,
        Av1Partition::VertA => PartitionType::VertA,
        Av1Partition::VertB => PartitionType::VertB,
        Av1Partition::Horz4 => PartitionType::Horz4,
        Av1Partition::Vert4 => PartitionType::Vert4,
    }
}

#[cfg(test)]
#[path = "partition_grid_test.rs"]
mod partition_grid_test;
