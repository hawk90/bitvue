//! The prologue, cell fill and failure policy the overlay grid extractors share: the grid's shape
//! and its overflow check, decoding the tile (a frame whose tile cannot be decoded is an error for
//! every grid), and filling one value per cell from the coding unit that covers it.
//!
//! What the extractors still do *differently*: whether the `MAX_GRID_BLOCKS` cap applies
//! (prediction mode/transform only; QP widens its cells instead, MV/energy/bit sit behind the
//! frame-size limit of the decode, which is reached first), and the cell size (see
//! `OVERLAY_BLOCK_SIZE`). Every cell grid fills with [`map_cells`]; the bit grid spreads each unit
//! over the cells it overlaps and only shares [`GridSpec`].

use std::sync::Arc;

use bitvue_engine::{limits::MAX_GRID_BLOCKS, BitvueError};

use super::cu_parser::parse_all_coding_units;
use super::cu_spatial_index::CuSpatialIndex;
use super::parser::ParsedFrame;
use super::provenance::{has_decodable_tile, no_decodable_tile};
use crate::tile::CodingUnit;

/// A grid of `grid_w` x `grid_h` cells of `block_w` x `block_h` pixels covering a frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct GridSpec {
    pub grid_w: u32,
    pub grid_h: u32,
    pub block_w: u32,
    pub block_h: u32,
    /// `grid_w * grid_h`.
    pub total: usize,
}

impl GridSpec {
    /// The grid covering `width` x `height` (partial cells at the right/bottom edge round up), or
    /// an error when its cell count does not fit in `u32`.
    pub(super) fn new(
        width: u32,
        height: u32,
        block_w: u32,
        block_h: u32,
    ) -> Result<Self, BitvueError> {
        let grid_w = width.div_ceil(block_w);
        let grid_h = height.div_ceil(block_h);
        let total = grid_w.checked_mul(grid_h).ok_or_else(|| {
            BitvueError::Decode(format!("Grid dimensions too large: {}x{}", grid_w, grid_h))
        })? as usize;
        Ok(Self {
            grid_w,
            grid_h,
            block_w,
            block_h,
            total,
        })
    }

    /// [`GridSpec::new`] for `parsed`'s frame size with square `block` x `block` cells.
    pub(super) fn for_frame(parsed: &ParsedFrame, block: u32) -> Result<Self, BitvueError> {
        Self::new(
            parsed.dimensions.width,
            parsed.dimensions.height,
            block,
            block,
        )
    }

    /// An error when the grid has more than [`MAX_GRID_BLOCKS`] cells.
    pub(super) fn ensure_within_max_blocks(&self) -> Result<(), BitvueError> {
        if self.total > MAX_GRID_BLOCKS {
            return Err(BitvueError::Decode(format!(
                "Grid exceeds maximum size: {}x{} = {} blocks",
                self.grid_w, self.grid_h, self.total
            )));
        }
        Ok(())
    }
}

/// The coding units of `parsed`'s tile; `None` when the frame has no decodable tile data, an
/// error when its tile cannot be parsed.
fn decode_units(parsed: &ParsedFrame) -> Result<Option<Arc<Vec<CodingUnit>>>, BitvueError> {
    if !has_decodable_tile(parsed) {
        return Ok(None);
    }
    parse_all_coding_units(parsed).map(Some)
}

/// The only failure policy (every grid; the partition grid does the same inline): the coding units of `parsed`'s tile; a frame without decodable tile data, or whose tile
/// cannot be parsed, is an error (there is no substitute).
pub(super) fn decode_units_strict(
    parsed: &ParsedFrame,
) -> Result<Arc<Vec<CodingUnit>>, BitvueError> {
    decode_units(parsed)?.ok_or_else(no_decodable_tile)
}

/// One value per cell (row-major): `cell_value` gets the coding unit covering the cell (the first
/// in decode order when several do), or `None` when no decoded unit covers it.
///
/// A unit that starts past the last row/column is clamped into it (see [`CuSpatialIndex`]).
pub(super) fn map_cells<T>(
    spec: &GridSpec,
    units: &[CodingUnit],
    mut cell_value: impl FnMut(Option<&CodingUnit>) -> T,
) -> Vec<T> {
    let index = CuSpatialIndex::new(units, spec.grid_w, spec.grid_h, spec.block_w, spec.block_h);
    let mut cells = Vec::with_capacity(spec.total);
    for grid_y in 0..spec.grid_h {
        for grid_x in 0..spec.grid_w {
            cells.push(cell_value(
                index.get_cu_index(grid_x, grid_y).map(|i| &units[i]),
            ));
        }
    }
    cells
}
