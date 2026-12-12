//! The quantizer-dependent middle of `uncompressed_header()` (spec 5.9.2): `quantization_params`,
//! `segmentation_params`, `delta_q_params` and `delta_lf_params`, plus the `CodedLossless` flag
//! that the later loop-filter / CDEF / loop-restoration sections key off. Split out of
//! `parse_frame_header_full`.

use super::loop_filters::parse_delta_lf_params;
use super::segmentation::{parse_segmentation_params, MAX_SEGMENTS};
use super::*;
use crate::frame_header::{parse_quantization_params, QuantizationParams};

/// What the earlier part of the header decided, which this section depends on.
pub(super) struct QuantizerInput<'a> {
    pub(super) primary_ref_frame: u32,
    pub(super) ref_frame_idx: &'a [u32; REFS_PER_FRAME],
    pub(super) allow_intrabc: bool,
}

pub(super) struct QuantizerSection {
    pub(super) quant: QuantizationParams,
    pub(super) segmentation: SegmentationInfo,
    pub(super) delta_q_present: bool,
    pub(super) delta_lf_present: bool,
    pub(super) delta_lf_multi: bool,
    pub(super) delta_q_res: u8,
    pub(super) delta_lf_res: u8,
    pub(super) coded_lossless: bool,
}

/// `SEG_LVL_ALT_Q` (spec 5.9.14 feature index 0).
const SEG_LVL_ALT_Q: usize = 0;

/// The per-segment quantizer facts the header derives once segmentation is known (spec 5.9.2):
/// each segment's `get_qindex(1, segmentId)` (spec 7.12.2, delta-Q of the block ignored) and its
/// `LosslessArray` entry. A block's `Lossless` is the entry of its `segment_id` (spec 5.11.5,
/// 5.11.7), which decides its transform size, transform type and chroma transform blocks; the
/// frame is `CodedLossless` only when all eight entries are set, whether or not a block uses
/// the segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SegmentLossless {
    pub(crate) qindex: [u8; MAX_SEGMENTS],
    pub(crate) lossless: [bool; MAX_SEGMENTS],
}

impl SegmentLossless {
    /// `deltas_zero`: `DeltaQYDc`, `DeltaQUDc`, `DeltaQUAc`, `DeltaQVDc` and `DeltaQVAc` are all 0.
    pub(crate) fn derive(
        base_q_idx: u8,
        deltas_zero: bool,
        segmentation: &SegmentationInfo,
    ) -> Self {
        // An inactive feature's data is 0 (`seg_feature_data`), which leaves base_q_idx as is.
        let qindex: [u8; MAX_SEGMENTS] = std::array::from_fn(|segment| {
            let data = segmentation.seg_feature_data(segment as u8, SEG_LVL_ALT_Q);
            (i32::from(base_q_idx) + i32::from(data)).clamp(0, 255) as u8
        });
        Self {
            qindex,
            lossless: qindex.map(|q| q == 0 && deltas_zero),
        }
    }

    /// `CodedLossless`: every segment is lossless.
    pub(crate) fn coded_lossless(&self) -> bool {
        self.lossless.iter().all(|&lossless| lossless)
    }
}

pub(super) fn read_quantizer_section(
    reader: &mut BitReader,
    seq: &SequenceHeader,
    ref_state: &RefFrameState,
    input: &QuantizerInput,
) -> Result<QuantizerSection> {
    let QuantizerInput {
        primary_ref_frame,
        ref_frame_idx,
        allow_intrabc,
    } = *input;
    let quant = parse_quantization_params(
        reader,
        seq.color_config.num_planes,
        seq.color_config.separate_uv_delta_q,
    )?;

    // `load_previous()`: a frame with a primary reference starts from that slot's segmentation
    // features (and none otherwise, `setup_past_independence`).
    let previous_segmentation = if primary_ref_frame == PRIMARY_REF_NONE {
        SegmentationFeatures::default()
    } else {
        ref_state.segmentation[ref_frame_idx[primary_ref_frame as usize] as usize % NUM_REF_FRAMES]
    };
    let segmentation =
        parse_segmentation_params(reader, primary_ref_frame, &previous_segmentation)?;

    let delta_q_present = if quant.base_q_idx > 0 {
        reader.read_bit()?
    } else {
        false
    };
    let delta_q_res = if delta_q_present {
        reader.read_bits(2)? as u8
    } else {
        0
    };
    let (delta_lf_present, delta_lf_multi, delta_lf_res) =
        parse_delta_lf_params(reader, delta_q_present, allow_intrabc)?;

    // spec 5.9.2: `CodedLossless` once every segment's `LosslessArray` entry is known, from the
    // segmentation features just read (or loaded from the primary reference frame).
    let coded_lossless =
        SegmentLossless::derive(quant.base_q_idx, quant.all_deltas_zero(), &segmentation)
            .coded_lossless();

    Ok(QuantizerSection {
        quant,
        segmentation,
        delta_q_present,
        delta_lf_present,
        delta_lf_multi,
        delta_q_res,
        delta_lf_res,
        coded_lossless,
    })
}

#[cfg(test)]
#[path = "quantizer_test.rs"]
mod quantizer_test;
