//! The prologue, cell fill and failure policy the overlay grid extractors share: the grid's shape
//! and its overflow check, decoding the tile (with an explicit policy for a frame whose tile
//! cannot be decoded), and filling one value per cell from the coding unit that covers
//! it.
//!
//! What the extractors still do *differently* is chosen here by name, not copied code: the failure
//! policy ([`decode_units_strict`] for QP/MV/prediction mode/transform, [`decode_units_or_zero`]
//! for energy/bit), whether the `MAX_GRID_BLOCKS` cap applies (prediction
//! mode/transform only), and which cell fill ([`map_cells`] for QP/MV/energy,
//! [`map_cells_by_superblock`] for prediction mode/transform; the bit grid spreads each unit over
//! the cells it overlaps and only shares [`GridSpec`]).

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
/// error when its tile cannot be parsed. The two public policies below differ only in what they
/// make of those two cases.
fn decode_units(parsed: &ParsedFrame) -> Result<Option<Arc<Vec<CodingUnit>>>, BitvueError> {
    if !has_decodable_tile(parsed) {
        return Ok(None);
    }
    parse_all_coding_units(parsed).map(Some)
}

/// Failure policy "strict" (QP, MV, prediction mode, transform; the partition grid does the same
/// inline): the coding units of `parsed`'s tile; a frame without decodable tile data, or whose tile
/// cannot be parsed, is an error (there is no substitute).
pub(super) fn decode_units_strict(
    parsed: &ParsedFrame,
) -> Result<Arc<Vec<CodingUnit>>, BitvueError> {
    decode_units(parsed)?.ok_or_else(no_decodable_tile)
}

/// Failure policy "zero grid" (energy, bit, where 0.0 is a real "nothing coded" value): the
/// coding units of `parsed`'s tile, or `None` -- which the caller turns into an all-zero grid --
/// when the frame has no decodable tile data or its tile cannot be parsed. A parse failure is
/// logged as a warning naming `grid`.
pub(super) fn decode_units_or_zero(
    parsed: &ParsedFrame,
    grid: &str,
) -> Option<Arc<Vec<CodingUnit>>> {
    decode_units(parsed).unwrap_or_else(|e| {
        tracing::warn!("Failed to parse coding units for {grid}: {e}, using zeros");
        None
    })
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

/// One value per cell (row-major), from the first unit in decode order *of the cell's
/// superblock* (`sb_size` pixels square) that overlaps the cell; `None` where none does.
///
/// On real decoder output this picks the same unit as [`map_cells`] for every cell
/// (`partition/grid_fill_equivalence_test.rs`, #621). It differs only on inputs a partition never
/// produces: a unit starting outside the frame (not clamped in here), a unit overlapping a cell of
/// another superblock (not seen from there), a zero-sized unit (overlaps nothing). Replacing it by
/// [`map_cells`] is therefore an output change on those inputs, not a refactor (#557).
///
/// O(cells + units): units are bucketed by superblock first, so a cell only tests the units of
/// its own superblock (typically 1-4) instead of all of them.
pub(super) fn map_cells_by_superblock<T>(
    spec: &GridSpec,
    sb_size: u32,
    units: &[CodingUnit],
    cell_value: impl Fn(&CodingUnit) -> T,
) -> Vec<Option<T>> {
    let GridSpec {
        grid_w,
        grid_h,
        block_w,
        block_h,
        total,
    } = *spec;

    let mut sb_index: std::collections::HashMap<(u32, u32), Vec<usize>> =
        std::collections::HashMap::new();
    for (cu_idx, cu) in units.iter().enumerate() {
        sb_index
            .entry((cu.x / sb_size, cu.y / sb_size))
            .or_default()
            .push(cu_idx);
    }

    let mut cells: Vec<Option<T>> = Vec::with_capacity(total);
    cells.resize_with(total, || None);
    for grid_y in 0..grid_h {
        for grid_x in 0..grid_w {
            let block_x = grid_x * block_w;
            let block_y = grid_y * block_h;
            let Some(cu_indices) = sb_index.get(&(block_x / sb_size, block_y / sb_size)) else {
                continue;
            };
            for &cu_idx in cu_indices {
                let cu = &units[cu_idx];
                if cu.x < block_x + block_w
                    && cu.x + cu.width > block_x
                    && cu.y < block_y + block_h
                    && cu.y + cu.height > block_y
                {
                    cells[(grid_y * grid_w + grid_x) as usize] = Some(cell_value(cu));
                    break;
                }
            }
        }
    }
    cells
}
