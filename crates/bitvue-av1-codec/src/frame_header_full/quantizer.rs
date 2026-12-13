//! The quantizer-dependent middle of `uncompressed_header()` (spec 5.9.2): `quantization_params`,
//! `segmentation_params`, `delta_q_params` and `delta_lf_params`, plus the `CodedLossless` flag
//! that the later loop-filter / CDEF / loop-restoration sections key off. Split out of
//! `parse_frame_header_full`.

use super::frame_prelude::FramePrelude;
use super::loop_filters::parse_delta_lf_params;
use super::segmentation::{parse_segmentation_params, MAX_SEGMENTS};
use super::size_and_refs::SizeAndRefs;
use super::*;
use crate::frame_header::{parse_quantization_params, QuantizationParams};

/// What the earlier part of the header decided, which this section depends on.
pub(super) struct QuantizerInput<'a> {
    pub(super) primary_ref_frame: u32,
    pub(super) ref_frame_idx: &'a [u32; REFS_PER_FRAME],
    pub(super) allow_intrabc: bool,
}

impl<'a> QuantizerInput<'a> {
    pub(super) fn new(prelude: &FramePrelude, refs: &'a SizeAndRefs) -> Self {
        Self {
            primary_ref_frame: prelude.primary_ref_frame,
            ref_frame_idx: &refs.ref_frame_idx,
            allow_intrabc: refs.allow_intrabc,
        }
    }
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
        // `ignoreDeltaQ` = 1: `CurrentQIndex` is not read, so any value will do.
        let qindex: [u8; MAX_SEGMENTS] = std::array::from_fn(|segment| {
            get_qindex(
                QIndexInputs {
                    ignore_delta_q: true,
                    base_q_idx,
                    delta_q_present: false,
                    current_q_index: base_q_idx,
                },
                segment as u8,
                segmentation,
            )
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

/// The frame and tile state `get_qindex` reads besides the segment (spec 7.12.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QIndexInputs {
    /// `ignoreDeltaQ`: 1 for the header's `LosslessArray` and the `transform_type` gate, 0 for a
    /// block's quantizer.
    pub(crate) ignore_delta_q: bool,
    pub(crate) base_q_idx: u8,
    pub(crate) delta_q_present: bool,
    /// `CurrentQIndex` (spec 5.11.39): `base_q_idx` at the start of each tile, then changed by every
    /// `delta_qindex` read (clipped to 1..=255).
    pub(crate) current_q_index: u8,
}

/// `get_qindex( ignoreDeltaQ, segmentId )` (spec 7.12.2): the quantizer index of a block of
/// `segment_id`. With `SEG_LVL_ALT_Q` active, `base_q_idx + data` -- or `CurrentQIndex + data` when
/// delta-Q counts and is present -- clipped to 0..=255; otherwise `CurrentQIndex` when delta-Q counts
/// and is present, else `base_q_idx`.
pub(crate) fn get_qindex(
    inputs: QIndexInputs,
    segment_id: u8,
    segmentation: &SegmentationInfo,
) -> u8 {
    let QIndexInputs {
        ignore_delta_q,
        base_q_idx,
        delta_q_present,
        current_q_index,
    } = inputs;
    let use_current = !ignore_delta_q && delta_q_present;
    if segmentation.seg_feature_active(segment_id, SEG_LVL_ALT_Q) {
        let data = i32::from(segmentation.seg_feature_data(segment_id, SEG_LVL_ALT_Q));
        let qindex = if use_current {
            i32::from(current_q_index) + data
        } else {
            i32::from(base_q_idx) + data
        };
        qindex.clamp(0, 255) as u8
    } else if use_current {
        current_q_index
    } else {
        base_q_idx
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
    let previous_segmentation = RefFrameState::primary_slot(primary_ref_frame, ref_frame_idx)
        .map_or_else(SegmentationFeatures::default, |slot| {
            ref_state.segmentation[slot]
        });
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
