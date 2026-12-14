//! The prologue and cell fill of the per-block grids of the partition family (prediction mode,
//! transform size): one cell per [`AV1_BLOCK_SIZE`] square, capped at `MAX_GRID_BLOCKS` cells,
//! strict about a frame whose tile cannot be decoded.

use super::super::grid_spec::{decode_units_strict, map_cells_by_superblock, GridSpec};
use super::super::parser::ParsedFrame;
use crate::tile::CodingUnit;
use bitvue_engine::{limits::AV1_BLOCK_SIZE, BitvueError};

/// One value per [`AV1_BLOCK_SIZE`] cell of `parsed` (row-major), from the coding unit covering
/// the cell ([`map_cells_by_superblock`]); `None` where the decode stopped before the cell.
///
/// An error when the grid's cell count overflows or exceeds `MAX_GRID_BLOCKS`, or when the frame
/// has no decodable tile data or its tile cannot be parsed. `what` names the values in the debug
/// log.
pub(super) fn av1_block_grid<T>(
    parsed: &ParsedFrame,
    what: &str,
    cell_value: impl Fn(&CodingUnit) -> T,
) -> Result<Vec<Option<T>>, BitvueError> {
    let spec = GridSpec::for_frame(parsed, AV1_BLOCK_SIZE)?;
    spec.ensure_within_max_blocks()?;

    let coding_units = decode_units_strict(parsed)?;
    tracing::debug!("Extracting {what} from {} coding units", coding_units.len());
    Ok(map_cells_by_superblock(
        &spec,
        parsed.dimensions.sb_size,
        &coding_units,
        cell_value,
    ))
}

/// The value of cell (`col`, `row`) of a row-major `grid_w` x `grid_h` grid; `None` outside the
/// grid, past the end of `cells`, or where the cell has no value.
pub(super) fn cell_at<T: Copy>(
    cells: &[Option<T>],
    grid_w: u32,
    grid_h: u32,
    col: u32,
    row: u32,
) -> Option<T> {
    if col >= grid_w || row >= grid_h {
        return None;
    }
    // Check for overflow in index calculation before casting
    let idx = (row as usize)
        .checked_mul(grid_w as usize)
        .and_then(|v| v.checked_add(col as usize))?;
    cells.get(idx).copied().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tile::TxSize;

    fn fill(spec: GridSpec, sb_size: u32, units: &[CodingUnit]) -> Vec<Option<u32>> {
        map_cells_by_superblock(&spec, sb_size, units, |cu| cu.tx_size.size())
    }

    /// Production only builds square-block grids; the fill takes both sizes, and each must be used
    /// on its own axis.
    #[test]
    fn rectangular_blocks_use_the_width_for_columns_and_the_height_for_rows() {
        let mut unit = CodingUnit::new(48, 8, 8, 8);
        unit.tx_size = TxSize::Tx8x8;
        // 32x8 blocks -> 2 columns x 4 rows; the unit sits in column 1, row 1.
        let spec = GridSpec::new(64, 32, 32, 8).unwrap();
        let expected: Vec<Option<u32>> = (0..8).map(|i| (i == 3).then_some(8)).collect();
        assert_eq!(fill(spec, 64, &[unit]), expected);
    }

    #[test]
    fn the_output_has_one_cell_per_grid_block_even_without_units() {
        let spec = GridSpec::new(32, 16, 16, 16).unwrap();
        assert_eq!(fill(spec, 64, &[]), vec![None, None]);
        let spec = GridSpec::new(0, 0, 16, 16).unwrap();
        assert_eq!(fill(spec, 64, &[]), Vec::<Option<u32>>::new());
    }

    /// The first unit in decode order of the cell's superblock that overlaps the cell wins; a
    /// unit is only looked up from its own (top-left) superblock.
    #[test]
    fn the_first_overlapping_unit_of_the_cells_superblock_wins() {
        let mut a = CodingUnit::new(0, 0, 32, 32);
        a.tx_size = TxSize::Tx4x4;
        let mut b = CodingUnit::new(0, 0, 64, 64);
        b.tx_size = TxSize::Tx16x16;
        let mut c = CodingUnit::new(0, 0, 128, 16);
        c.tx_size = TxSize::Tx64x64;
        let spec = GridSpec::new(128, 32, 32, 32).unwrap();
        // cell 0: a (first), cell 1: b, cells 2-3 (superblock 1): nothing starts there.
        assert_eq!(
            fill(spec, 64, &[a, b, c]),
            vec![Some(4), Some(16), None, None]
        );
    }

    proptest::proptest! {
        /// `cell_at` is row-major indexing that is `None` off the grid and past the cells.
        #[test]
        fn cell_at_indexes_row_major_within_the_grid(
            grid_w in 0u32..12,
            grid_h in 0u32..12,
            cells in proptest::collection::vec(proptest::option::of(0u8..9), 0..160),
            col in 0u32..14,
            row in 0u32..14,
        ) {
            let want = if col < grid_w && row < grid_h {
                cells.get((row * grid_w + col) as usize).copied().flatten()
            } else {
                None
            };
            proptest::prop_assert_eq!(cell_at(&cells, grid_w, grid_h, col, row), want);
        }
    }

    /// An index past `usize` is no cell (only reachable with a grid far larger than memory).
    #[test]
    fn cell_at_far_off_the_end_is_none() {
        assert_eq!(
            cell_at(&[Some(1u8)], u32::MAX, u32::MAX, u32::MAX - 1, u32::MAX - 1),
            None
        );
    }
}
