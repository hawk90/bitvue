//! Overlay grids of a VP9 frame: QP, prediction mode / motion vector and partition.
//!
//! This crate parses the uncompressed header only: it has no decoder for the compressed header,
//! the partition / mode info syntax or the coefficient tokens of the tile data. So no block of a
//! frame is decoded, and nothing is filled in for what was not (#1133, lesson L3). Every frame's
//! [`frame_provenance`] is [`Provenance::Scaffold`], and the grids hold only what the spec infers
//! from the uncompressed header:
//!
//! - QP: `get_qindex()` (8.6.1) of a block is `base_q_idx` unless the block's segment has the
//!   `SEG_LVL_ALT_Q` feature. Segment ids are tile data, so the qindex is known only when it is
//!   the same for all eight segments (segmentation off, no segment with the feature, or every
//!   segment giving the same value); otherwise every cell is [`QP_MISSING`].
//! - Prediction mode: a frame with `FrameIsIntra` (a key frame or `intra_only`) codes every
//!   block with `intra_frame_mode_info()`, so every block is intra; in other frames the mode is
//!   not known (`BlockMode::None`).
//! - Motion vectors: none (`MISSING`).
//! - Partitions: none.
//!
//! A frame with `show_existing_frame` codes no data of its own: every cell is missing.
//!
//! An honest Verified needs the whole tile decoded: the end check would be the bool decoder's
//! padding (9.2.3 `exit_bool()`: the padding after the last symbol is zero) reached exactly at
//! the tile size, which only holds after every partition, mode info and coefficient token of the
//! tile has been read.

use crate::frame_header::FrameHeader;
pub use bitvue_engine::decode_provenance::{DecodeOutcome, Provenance};
use bitvue_engine::{
    limits::{MAX_GRID_BLOCKS, MAX_GRID_DIMENSION},
    mv_overlay::{BlockMode, MVGrid, MotionVector as CoreMV},
    partition_grid::PartitionGrid,
    qp_heatmap::{QPGrid, QP_MISSING},
    BitvueError,
};

/// VP9 superblock size (64x64 luma samples).
const SB_SIZE: u32 = 64;

/// Grid of `ceil(w / block) x ceil(h / block)` blocks, checked against
/// [`MAX_GRID_DIMENSION`] and [`MAX_GRID_BLOCKS`], the grid size limits of the other codecs.
fn grid_dims(w: u32, h: u32, block: u32) -> Result<(u32, u32, usize), BitvueError> {
    let (gw, gh) = (w.div_ceil(block), h.div_ceil(block));
    if gw > MAX_GRID_DIMENSION || gh > MAX_GRID_DIMENSION {
        return Err(BitvueError::Decode(format!(
            "Grid dimensions {gw}x{gh} exceed maximum {MAX_GRID_DIMENSION}"
        )));
    }
    let total = gw as usize * gh as usize;
    if total > MAX_GRID_BLOCKS {
        return Err(BitvueError::Decode(format!(
            "Grid block count {total} exceeds maximum {MAX_GRID_BLOCKS}"
        )));
    }
    Ok((gw, gh, total))
}

/// `get_qindex(0, segment_id)` (8.6.1) for every segment id.
fn segment_qindex(h: &FrameHeader) -> [i16; 8] {
    let seg = &h.segmentation;
    let base = i16::from(h.quantization.base_q_idx);
    std::array::from_fn(|id| {
        if seg.enabled && seg.feature_enabled[id][0] {
            let data = seg.feature_data[id][0];
            if seg.abs_or_delta_update {
                data.clamp(0, 255)
            } else {
                (base + data).clamp(0, 255)
            }
        } else {
            base
        }
    })
}

/// The qindex of every block of the frame when the uncompressed header determines it (see the
/// module documentation).
fn frame_qindex(h: &FrameHeader) -> Option<i16> {
    if h.show_existing_frame {
        return None;
    }
    let q = segment_qindex(h);
    q.iter().all(|&v| v == q[0]).then_some(q[0])
}

/// What was decoded of the frame, in superblocks: nothing (see the module documentation).
pub fn decode_outcome(frame_header: &FrameHeader) -> Result<DecodeOutcome, BitvueError> {
    let (_, _, total) = grid_dims(frame_header.width, frame_header.height, SB_SIZE)?;
    Ok(DecodeOutcome {
        units_total: total as u32,
        units_decoded: 0,
        end_conformant: false,
    })
}

/// The [`Provenance`] of the frame's grids: always [`Provenance::Scaffold`], no tile data being
/// decoded (see the module documentation).
pub fn frame_provenance(frame_header: &FrameHeader) -> Provenance {
    decode_outcome(frame_header).map_or(Provenance::Scaffold, |o| o.provenance())
}

/// QP grid (qindex per 64x64 superblock): the frame's qindex when the uncompressed header
/// determines it for every block (8.6.1), [`QP_MISSING`] otherwise.
pub fn extract_qp_grid(frame_header: &FrameHeader) -> Result<QPGrid, BitvueError> {
    let (gw, gh, total) = grid_dims(frame_header.width, frame_header.height, SB_SIZE)?;
    let q = frame_qindex(frame_header).unwrap_or(QP_MISSING);
    Ok(QPGrid::new(
        gw,
        gh,
        SB_SIZE,
        SB_SIZE,
        vec![q; total],
        QP_MISSING,
    ))
}

/// MV grid (16x16 blocks): no motion vector; every block intra in a frame with `FrameIsIntra`,
/// `BlockMode::None` otherwise.
pub fn extract_mv_grid(frame_header: &FrameHeader) -> Result<MVGrid, BitvueError> {
    let block = 16u32;
    let (_, _, total) = grid_dims(frame_header.width, frame_header.height, block)?;
    let intra = !frame_header.show_existing_frame && frame_header.is_intra_only();
    let mode = if intra {
        BlockMode::Intra
    } else {
        BlockMode::None
    };
    Ok(MVGrid::new(
        frame_header.width,
        frame_header.height,
        block,
        block,
        vec![CoreMV::MISSING; total],
        vec![CoreMV::MISSING; total],
        Some(vec![mode; total]),
    ))
}

/// Partition grid: no block, no partition being decoded.
pub fn extract_partition_grid(frame_header: &FrameHeader) -> Result<PartitionGrid, BitvueError> {
    grid_dims(frame_header.width, frame_header.height, SB_SIZE)?;
    Ok(PartitionGrid::new(
        frame_header.width,
        frame_header.height,
        SB_SIZE,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_header::{FrameType, Quantization};

    fn header(width: u32, height: u32, frame_type: FrameType, base_q_idx: u8) -> FrameHeader {
        FrameHeader {
            frame_type,
            width,
            height,
            quantization: Quantization {
                base_q_idx,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn qp_is_base_q_idx_without_segment_alt_q() {
        let g = extract_qp_grid(&header(160, 120, FrameType::Key, 30)).unwrap();
        assert_eq!((g.grid_w, g.grid_h), (3, 2));
        assert!(g.qp.iter().all(|&q| q == 30));
        assert_eq!(g.missing, QP_MISSING);
    }

    #[test]
    fn qp_is_missing_when_segments_differ() {
        let mut h = header(128, 64, FrameType::Inter, 100);
        h.segmentation.enabled = true;
        h.segmentation.feature_enabled[3][0] = true;
        h.segmentation.feature_data[3][0] = -20;
        let g = extract_qp_grid(&h).unwrap();
        assert!(g.qp.iter().all(|&q| q == QP_MISSING));
        // Every segment with the same absolute qindex: known.
        h.segmentation.abs_or_delta_update = true;
        for id in 0..8 {
            h.segmentation.feature_enabled[id][0] = true;
            h.segmentation.feature_data[id][0] = 77;
        }
        assert!(extract_qp_grid(&h).unwrap().qp.iter().all(|&q| q == 77));
        // Segmentation off: the features do not apply.
        h.segmentation.enabled = false;
        assert!(extract_qp_grid(&h).unwrap().qp.iter().all(|&q| q == 100));
    }

    #[test]
    fn show_existing_frame_has_no_values() {
        let mut h = header(64, 64, FrameType::Key, 50);
        h.show_existing_frame = true;
        assert_eq!(extract_qp_grid(&h).unwrap().qp, vec![QP_MISSING]);
        let mv = extract_mv_grid(&h).unwrap();
        assert!(mv.mode.unwrap().iter().all(|&m| m == BlockMode::None));
    }

    #[test]
    fn modes_are_intra_only_in_intra_frames_and_no_vector_is_made_up() {
        let key = extract_mv_grid(&header(640, 480, FrameType::Key, 50)).unwrap();
        assert_eq!((key.grid_w, key.grid_h), (40, 30));
        assert!(key.mode.unwrap().iter().all(|&m| m == BlockMode::Intra));
        let mut io = header(64, 64, FrameType::Inter, 50);
        io.intra_only = true;
        let io = extract_mv_grid(&io).unwrap();
        assert!(io.mode.unwrap().iter().all(|&m| m == BlockMode::Intra));
        let inter = extract_mv_grid(&header(320, 240, FrameType::Inter, 80)).unwrap();
        assert!(inter.mode.unwrap().iter().all(|&m| m == BlockMode::None));
        assert!(inter
            .mv_l0
            .iter()
            .chain(&inter.mv_l1)
            .chain(&key.mv_l0)
            .all(|v| v.is_missing()));
    }

    #[test]
    fn nothing_is_decoded() {
        let h = header(1920, 1080, FrameType::Inter, 100);
        assert!(extract_partition_grid(&h).unwrap().blocks.is_empty());
        let o = decode_outcome(&h).unwrap();
        assert_eq!((o.units_total, o.units_decoded), (30 * 17, 0));
        assert_eq!(frame_provenance(&h), Provenance::Scaffold);
    }

    /// The grids are capped like the other codecs' grids: 8K fits, a frame over
    /// MAX_GRID_DIMENSION 16x16 blocks wide or MAX_GRID_BLOCKS blocks does not.
    #[test]
    fn grids_are_capped_at_max_grid_blocks() {
        let h = header(7680, 4320, FrameType::Inter, 100);
        assert!(extract_mv_grid(&h).is_ok());
        let wide = header(16 * (MAX_GRID_DIMENSION + 1), 16, FrameType::Inter, 100);
        assert!(extract_mv_grid(&wide).is_err());
        let side = 16 * MAX_GRID_DIMENSION;
        // MAX_GRID_DIMENSION^2 blocks is the cap itself: allowed; one row more is not.
        assert!(extract_mv_grid(&header(side, side, FrameType::Inter, 1)).is_ok());
        assert!(extract_mv_grid(&header(side, side + 16, FrameType::Inter, 1)).is_err());
        let huge = header(65535, 65535, FrameType::Inter, 100);
        assert!(extract_mv_grid(&huge).is_err());
        assert!(extract_qp_grid(&huge).is_err());
        assert!(extract_partition_grid(&huge).is_err());
        assert!(decode_outcome(&huge).is_err());
        assert_eq!(frame_provenance(&huge), Provenance::Scaffold);
    }
}
