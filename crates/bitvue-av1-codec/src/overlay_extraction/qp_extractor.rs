//! QP (Quantization Parameter) grid extraction
//!
//! Provides functions to extract QP heatmap data from AV1 bitstreams.

use bitvue_engine::qp_heatmap::QPGrid;
use bitvue_engine::{limits::MAX_GRID_BLOCKS, BitvueError};

use super::grid_spec::{decode_units_strict, map_cells, GridSpec};
use super::parser::ParsedFrame;
use super::OVERLAY_BLOCK_SIZE;
use crate::frame_header_full::{get_qindex, QIndexInputs};
use crate::tile::CodingUnit;
use crate::Qp;

/// `QPGrid::missing`'s default: a cell no decoded block covers.
const MISSING_QP: i16 = -1;

/// Extract QP Grid from AV1 bitstream data
///
/// Parses `obu_data` and extracts the per-block QP of its decoded coding units; see
/// [`extract_qp_grid_from_parsed`]. A frame without decodable tile data is an error.
pub fn extract_qp_grid(
    obu_data: &[u8],
    frame_index: usize,
    base_qp: i16,
) -> Result<QPGrid, BitvueError> {
    let parsed = ParsedFrame::parse(obu_data)?;
    extract_qp_grid_from_parsed(&parsed, frame_index, base_qp)
}

/// Extract QP Grid from cached frame data
///
/// **Current Implementation**:
/// - Parses tile data to extract actual QP values from coding units
/// - Fails if the frame has no decodable tile data; cells past the point where decoding stopped
///   hold the grid's missing-value marker
/// - Uses actual QP values from AV1 bitstream
///
/// This is more efficient when extracting multiple overlays
/// from the same frame.
pub fn extract_qp_grid_from_parsed(
    parsed: &ParsedFrame,
    _frame_index: usize,
    base_qp: i16,
) -> Result<QPGrid, BitvueError> {
    // Validate QP range for type safety
    let qp = Qp::new(base_qp)?;

    extract_qp_grid_from_parsed_typed(parsed, _frame_index, qp)
}

/// Extract QP Grid from cached frame data with type-safe Qp parameter
///
/// Internal function that uses the Qp newtype for type safety.
fn extract_qp_grid_from_parsed_typed(
    parsed: &ParsedFrame,
    _frame_index: usize,
    base_qp: Qp,
) -> Result<QPGrid, BitvueError> {
    let cell = qp_cell_size(parsed.dimensions.width, parsed.dimensions.height);
    let spec = GridSpec::new(
        parsed.dimensions.width,
        parsed.dimensions.height,
        cell,
        cell,
    )?;
    // The frame's own base_q_idx; the caller's value only when the header was not parsed.
    let base_q_idx = parsed
        .frame_type
        .base_qp
        .unwrap_or(base_qp.value().clamp(0, 255) as u8);

    let coding_units = decode_units_strict(parsed)?;
    tracing::debug!(
        "Extracting QP values from {} coding units",
        coding_units.len()
    );
    // O(1) coding unit lookup per cell (a linear search was O(n^2): 510k comparisons for 1080p).
    // Blocks start on the 4x4 grid and cover whole 4x4 units, so with 4x4 cells every cell is
    // inside exactly one block; with larger cells (large frames) a cell shows the first block of
    // it in decode order.
    let qp = map_cells(&spec, &coding_units, |cu| {
        cu.map_or(MISSING_QP, |cu| {
            i16::from(block_qindex(parsed, cu, base_q_idx))
        })
    });
    Ok(QPGrid::new(
        spec.grid_w,
        spec.grid_h,
        spec.block_w,
        spec.block_h,
        qp,
        MISSING_QP,
    ))
}

/// The QP grid's cell size in pixels: one cell per 4x4 unit (the smallest AV1 block, so every
/// block's own qindex shows, #1008), doubled until the grid fits in [`MAX_GRID_BLOCKS`] cells
/// (4x4 up to 2048x2048 luma samples, so 1080p; 8x8 for 4K, 16x16 for 8K), and never larger than
/// [`OVERLAY_BLOCK_SIZE`] (the cell size before #1008).
pub(crate) fn qp_cell_size(width: u32, height: u32) -> u32 {
    let cells = |size: u32| u64::from(width.div_ceil(size)) * u64::from(height.div_ceil(size));
    let mut size = 4;
    while size < OVERLAY_BLOCK_SIZE && cells(size) > MAX_GRID_BLOCKS as u64 {
        size *= 2;
    }
    size
}

/// The quantizer index the block dequantizes with: `get_qindex(0, segment_id)` (spec 7.12.2, used
/// by `get_dc_quant`/`get_ac_quant`), i.e. the superblock's `CurrentQIndex` when delta-Q is
/// present (`cu.qp`), else `base_q_idx`, with the block segment's `SEG_LVL_ALT_Q` added and clipped
/// to 0..=255.
pub(crate) fn block_qindex(parsed: &ParsedFrame, cu: &CodingUnit, base_q_idx: u8) -> u8 {
    let current_q_index = cu.qp.map_or(base_q_idx, |q| q.clamp(0, 255) as u8);
    get_qindex(
        QIndexInputs {
            ignore_delta_q: false,
            base_q_idx,
            delta_q_present: parsed.delta_q_enabled,
            current_q_index,
        },
        cu.segment_id,
        &parsed.segmentation,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_obu_data() -> Vec<u8> {
        // Minimal OBU data with sequence header and frame header
        let mut data = Vec::new();

        // Temporal delimiter OBU (type 2, size 0)
        data.extend_from_slice(&[0x12, 0x00]);

        // Sequence header OBU (type 1, size ~20)
        data.extend_from_slice(&[0x0A, 0x14]); // OBU header
        data.extend_from_slice(&[0x00u8; 20]); // Payload placeholder

        // Frame header OBU (type 3, size ~10)
        data.extend_from_slice(&[0x1A, 0x0A]); // OBU header
        data.extend_from_slice(&[0x00u8; 10]); // Payload placeholder

        data
    }

    #[test]
    fn placeholder_obus_give_an_error_and_an_out_of_range_qp_is_rejected() {
        let obu_data = create_test_obu_data();

        // No tile data in the placeholder bytes: nothing to extract, nothing invented.
        assert!(extract_qp_grid(&obu_data, 0, 32).is_err());
        // Out-of-range base QPs are rejected before anything else.
        assert!(extract_qp_grid(&obu_data, 0, 256).is_err());
        assert!(extract_qp_grid(&obu_data, 0, -1).is_err());
    }

    #[test]
    fn test_qp_grid_coverage_calculation() {
        // Arrange: Create grid with some missing values
        let grid_w = 4;
        let grid_h = 3;
        let mut qp = vec![32i16; 12];
        qp[2] = -1; // Missing value
        qp[5] = -1; // Missing value
        qp[8] = -1; // Missing value

        // Act
        let grid = QPGrid::new(grid_w, grid_h, 64, 64, qp, -1);

        // Assert: Coverage should exclude missing values
        let coverage = grid.coverage_percent();
        assert_eq!(coverage, 75.0, "Coverage should be 75% (9/12 valid)");
    }

    #[test]
    fn test_qp_grid_bounds_checking() {
        // Arrange
        let qp = vec![32i16; 12];
        let grid = QPGrid::new(4, 3, 64, 64, qp, -1);

        // Act & Assert: Valid bounds
        assert_eq!(grid.get(0, 0), Some(32));
        assert_eq!(grid.get(3, 2), Some(32));

        // Act & Assert: Out of bounds
        assert_eq!(
            grid.get(4, 0),
            None,
            "Should return None for out of bounds (x)"
        );
        assert_eq!(
            grid.get(0, 3),
            None,
            "Should return None for out of bounds (y)"
        );
    }

    /// A frame with segment 4's `SEG_LVL_ALT_Q` = `alt_q`.
    fn frame(delta_q: bool, alt_q: i16) -> ParsedFrame {
        let mut frame = ParsedFrame::parse(&[]).unwrap();
        frame.delta_q_enabled = delta_q;
        frame.segmentation.enabled = true;
        frame.segmentation.feature_enabled[4][0] = true;
        frame.segmentation.feature_data[4][0] = alt_q;
        frame
    }

    fn unit(segment_id: u8, qp: Option<i16>) -> CodingUnit {
        let mut cu = CodingUnit::new(0, 0, 8, 8);
        cu.segment_id = segment_id;
        cu.qp = qp;
        cu
    }

    /// The block's own segment and `CurrentQIndex` (`cu.qp`) with delta-Q; `base_q_idx` and the
    /// segment without it.
    #[test]
    fn block_qindex_takes_the_blocks_segment_and_current_index() {
        let f = frame(true, -9);
        assert_eq!(block_qindex(&f, &unit(4, Some(30)), 50), 21);
        assert_eq!(block_qindex(&f, &unit(3, Some(30)), 50), 30);
        // no CurrentQIndex recorded: base_q_idx stands in for it
        assert_eq!(block_qindex(&f, &unit(4, None), 50), 41);
        let f = frame(false, -9);
        assert_eq!(block_qindex(&f, &unit(4, Some(30)), 50), 41);
        assert_eq!(block_qindex(&f, &unit(3, Some(30)), 50), 50);
    }

    /// An out-of-range `cu.qp` (not produced by the parser, which clips to 1..=255) is clipped
    /// before the segment data is added rather than wrapped.
    #[test]
    fn block_qindex_clips_an_out_of_range_current_index() {
        let f = frame(true, 0);
        assert_eq!(block_qindex(&f, &unit(4, Some(300)), 50), 255);
        assert_eq!(block_qindex(&f, &unit(4, Some(-5)), 50), 0);
        assert_eq!(block_qindex(&f, &unit(0, Some(256)), 50), 255);
    }

    /// The grid takes the frame's `base_q_idx` over the caller's `base_qp`; the caller's value
    /// stands in only when the header was not parsed.
    #[test]
    fn the_grid_prefers_the_frames_base_index_over_the_callers() {
        let frames = super::super::cu_parser::test_support::decode_clip_frames(include_bytes!(
            "../../../../test_data/av1_aomenc_segmentation_palette.ivf"
        ));
        let key = &frames[0];
        let a = extract_qp_grid_from_parsed(key, 0, 15).unwrap();
        let b = extract_qp_grid_from_parsed(key, 0, 200).unwrap();
        assert_eq!(a.qp, b.qp);
        assert_eq!((a.qp[0], a.qp_min, a.qp_max), (26, 2, 26));
        // Without a parsed base_q_idx (same decoded blocks) the caller's 200 is the base: every
        // cell moves by 185, none reaches the 255 clip.
        let mut unparsed = (**key).clone();
        unparsed.frame_type.base_qp = None;
        let c = extract_qp_grid_from_parsed(&unparsed, 0, 200).unwrap();
        assert_eq!(c.qp, a.qp.iter().map(|q| q + 185).collect::<Vec<_>>());
    }

    // ---- qp_cell_size -------------------------------------------------------------------

    fn cells(width: u32, height: u32, size: u32) -> u64 {
        u64::from(width.div_ceil(size)) * u64::from(height.div_ceil(size))
    }

    #[test]
    fn the_cell_is_4x4_while_the_grid_fits_and_doubles_at_the_limit() {
        // Every clip size in test_data, 1080p, and the exact limits (262,144 cells).
        for (w, h) in [
            (1, 1),
            (128, 128),
            (192, 128),
            (194, 72),
            (1920, 1080),
            (2048, 2048),
        ] {
            assert_eq!(qp_cell_size(w, h), 4, "{w}x{h}");
        }
        assert_eq!(qp_cell_size(2049, 2048), 8, "one 4x4 column over");
        assert_eq!(qp_cell_size(2048, 2049), 8, "one 4x4 row over");
        assert_eq!(qp_cell_size(3840, 2160), 8, "4K");
        assert_eq!(qp_cell_size(4096, 4096), 8);
        assert_eq!(qp_cell_size(4097, 4096), 16);
        assert_eq!(qp_cell_size(7680, 4320), 16, "8K");
        assert_eq!(qp_cell_size(16384, 16384), 32);
        assert_eq!(qp_cell_size(32768, 32768), 64);
        // Past what even 64x64 cells fit: the old cell size, never larger.
        assert_eq!(qp_cell_size(65536, 65536), OVERLAY_BLOCK_SIZE);
        assert_eq!(qp_cell_size(u32::MAX, u32::MAX), OVERLAY_BLOCK_SIZE);
        // A long thin frame counts cells, not a side.
        assert_eq!(qp_cell_size(1 << 20, 1), 4);
        assert_eq!(qp_cell_size(1 << 21, 1), 8);
        assert_eq!(qp_cell_size(0, 0), 4);
    }

    proptest::proptest! {
        /// The cell is the smallest power of two from 4 to 64 whose grid fits.
        #[test]
        fn the_cell_is_the_smallest_that_fits(w in 0u32..70_000, h in 0u32..70_000) {
            let size = qp_cell_size(w, h);
            proptest::prop_assert!([4, 8, 16, 32, 64].contains(&size));
            proptest::prop_assert!(
                size == OVERLAY_BLOCK_SIZE || cells(w, h, size) <= MAX_GRID_BLOCKS as u64
            );
            if size > 4 {
                proptest::prop_assert!(cells(w, h, size / 2) > MAX_GRID_BLOCKS as u64);
            }
        }
    }
}

#[cfg(test)]
#[path = "qp_extractor_oracle_test.rs"]
mod oracle_test;
