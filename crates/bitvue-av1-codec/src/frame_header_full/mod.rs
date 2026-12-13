//! Full `uncompressed_header()` parsing (AV1 spec Section 5.9.2), extending
//! [`crate::frame_header::parse_frame_header_basic`] through the sections that basic parsing
//! deliberately skips: `segmentation_params`, `loop_filter_params`, `cdef_params`, `lr_params`,
//! `read_tx_mode`, `frame_reference_mode`, `skip_mode_params`, `global_motion_params`, and
//! `film_grain_params`. Exists to feed [`crate::advanced_features`]'s CDEF/loop-restoration/
//! film-grain/super-resolution extractors real (non-default) `FrameHeader` fields -- those
//! extractors already existed and worked, but nothing in the codebase ever produced a
//! `FrameHeader` with `cdef_damping`/`loop_restoration`/`film_grain`/`super_resolution`
//! populated (`parse_frame_header_basic` always leaves them at `Default::default()`).
//!
//! # Why this needs real sequence-header context (and `parse_frame_header_basic` didn't)
//!
//! `parse_frame_header_basic` hardcodes several assumptions specifically so it can avoid needing
//! a `SequenceHeader` (see its own module doc). Reaching `cdef_params()`/`lr_params()`/
//! `film_grain_params()` correctly requires actually knowing `enable_cdef`/`enable_restoration`/
//! `enable_superres`/`enable_order_hint`/`use_128x128_superblock`/color config -- all real
//! sequence-header fields, not assumption placeholders. `parse_sequence_header` (this crate)
//! already parses all of these; this module is the first caller to actually need that context
//! for a *frame* header.
//!
//! # Why this needs cross-frame state (and `get_frame_analysis` didn't)
//!
//! `skip_mode_params()`'s bit *presence* (not just its value) depends on comparing the current
//! frame's reference frames' order hints against each other -- which requires knowing each
//! reference slot's order hint, which is only knowable by having processed every earlier frame in
//! decode order and tracked `RefOrderHint[8]` (updated via each frame's `refresh_frame_flags`).
//! The global-motion parameters are coded relative to `PrevGmParams` (the primary reference
//! frame's saved `gm_params`), so `RefFrameState` keeps those per slot as well, next to the
//! segmentation features. This is NOT a general decoder simulation: it does not need
//! probability/CDF state or tile/pixel data.
//!
//! Callers must parse every frame from index 0 up to and including the target frame, in decode
//! order, threading the same `RefFrameState` through each call -- the same "start from the
//! beginning" pattern `debug_yuv::find_first_diff` already uses for a different reason
//! (single-pass streaming decode instead of redecode-per-call).
//!
//! # Known unsupported case: short reference-frame signaling
//!
//! `frame_refs_short_signaling` (an inter-frame flag, present only when `enable_order_hint`) can
//! select "short" ref-frame signaling, which requires `set_frame_refs()` -- a real reference-slot
//! selection *algorithm* (nearest/furthest-by-order-hint search across all 8 ref slots), not just
//! more bits to read. This module does not implement it; a frame using short signaling returns
//! `Err`. This mirrors `parse_frame_header_basic`'s own precedent of documented, narrower scope
//! rather than full generality (see its module doc's own assumption list).
//!
//! No independent decoder oracle validates this beyond the real AV1 test fixture parsing without
//! error end-to-end and producing internally-consistent (non-default, in-range) values -- the
//! `dav1d` Rust crate (used elsewhere in this workspace for pixel decode) does not expose header
//! introspection, so there is no independent ground truth to diff against, unlike e.g.
//! `decode_bridge`'s pixel-byte tests pinned against known-correct output.

mod assemble;
mod coding_tools;
mod film_grain;
mod frame_prelude;
mod frame_size;
mod global_motion;
mod loop_filters;
mod payloads;
mod quantizer;
mod ref_state;
mod segmentation;
mod show_existing;
mod size_and_refs;
mod skip_mode;
mod tile_info;

pub use self::global_motion::{GmParams, GM_IDENTITY_PARAMS};
pub(crate) use self::global_motion::{GM_TYPE_IDENTITY, GM_TYPE_ROTZOOM, GM_TYPE_TRANSLATION};
pub use self::payloads::{
    find_frame_header_payload, find_frame_header_payloads, thread_ref_state_before,
};
pub(crate) use self::quantizer::{get_qindex, QIndexInputs, SegmentLossless};
pub use self::ref_state::{ref_frame_sign_bias, ref_order_distance, RefFrameState};
pub use self::segmentation::SegmentationInfo;
pub(crate) use self::segmentation::{SEG_LVL_GLOBALMV, SEG_LVL_REF_FRAME, SEG_LVL_SKIP};
pub use self::skip_mode::relative_dist;
use self::{
    assemble::{
        assemble_frame_header, ref_scaled_flags, refresh_ref_slots, HeaderSections, SavedFrame,
    },
    coding_tools::{read_coding_tools, CodingToolsInput},
    frame_prelude::{read_frame_prelude, read_temporal_point_info, Layer},
    global_motion::parse_global_motion_params,
    quantizer::{read_quantizer_section, QuantizerInput},
    segmentation::SegmentationFeatures,
    show_existing::parse_show_existing_frame,
    size_and_refs::{read_size_and_refs, SizeAndRefsInput},
    skip_mode::read_skip_mode_params,
    tile_info::read_tile_info,
};

use crate::bitreader::BitReader;
use crate::frame_header::{
    header_size_bytes, CdefInfo, CdefStrengths, FilmGrainInfo, FrameHeader, FrameType,
    LoopFilterInfo, LoopRestorationInfo, LoopRestorationType, SuperResolutionInfo, TxfmMode,
};
use crate::sequence::SequenceHeader;
use bitvue_engine::{BitvueError, Result};

const NUM_REF_FRAMES: usize = 8;
const REFS_PER_FRAME: usize = 7;
const PRIMARY_REF_NONE: u32 = 7;
const SELECT_SCREEN_CONTENT_TOOLS: u32 = 2;
const SELECT_INTEGER_MV: u32 = 2;

fn err(msg: impl Into<String>) -> BitvueError {
    BitvueError::Decode(msg.into())
}

/// `OrderHintBits` (spec 5.5.1): `order_hint_bits_minus_1 + 1`, or 0 without order hints.
fn order_hint_bits(seq: &SequenceHeader) -> u32 {
    seq.order_hint_bits_minus_1.map_or(0, |v| u32::from(v) + 1)
}

/// `idLen` (spec 5.9.2), the width of `current_frame_id` and `display_frame_id`: meaningful only
/// when `frame_id_numbers_present_flag` is set.
fn frame_id_len(seq: &SequenceHeader) -> u8 {
    seq.additional_frame_id_length_minus_1.unwrap_or(0)
        + seq.delta_frame_id_length_minus_2.unwrap_or(0)
        + 3
}

/// `ns(n)` -- non-symmetric unsigned encoding (AV1 spec 4.10.7). Reads `ceil(log2(n))` or
/// `floor(log2(n))+1` bits depending on where the value falls, so it isn't a fixed-width read.
fn read_ns(reader: &mut BitReader, n: u32) -> Result<u32> {
    if n <= 1 {
        return Ok(0);
    }
    let w = 32 - (n - 1).leading_zeros(); // FloorLog2(n) + 1, for n > 1
    let m = (1u32 << w) - n;
    let v = reader.read_bits((w - 1) as u8)?;
    if v < m {
        return Ok(v);
    }
    let extra_bit = reader.read_bit()?;
    Ok((v << 1) - m + u32::from(extra_bit))
}

fn tile_log2(blk_size: u32, target: u32) -> u32 {
    let mut k = 0u32;
    while (blk_size << k) < target {
        k += 1;
    }
    k
}

/// Parses one frame header OBU payload completely (through `film_grain_params()`), given real
/// sequence-header context and the reference-slot state accumulated from every earlier frame in
/// decode order. See module doc for the cross-frame state requirement and the short
/// reference-signaling limitation.
pub fn parse_frame_header_full(
    payload: &[u8],
    seq: &SequenceHeader,
    ref_state: &mut RefFrameState,
) -> std::result::Result<FrameHeader, BitvueError> {
    parse_frame_header_full_for_layer(payload, seq, ref_state, 0, 0)
}

/// [`parse_frame_header_full`] for a header carried by an OBU of the given `temporal_id` and
/// `spatial_id` (its OBU extension; both 0 without one). The layers only matter to a stream whose
/// sequence header has a decoder model and a layered operating point: `buffer_removal_time` is
/// present for an operating point only if it contains the frame's layers (spec 5.9.2).
pub fn parse_frame_header_full_for_layer(
    payload: &[u8],
    seq: &SequenceHeader,
    ref_state: &mut RefFrameState,
    temporal_id: u8,
    spatial_id: u8,
) -> std::result::Result<FrameHeader, BitvueError> {
    let mut reader = BitReader::new(payload);
    let show_existing_frame = !seq.reduced_still_picture_header && reader.read_bit()?;
    if show_existing_frame {
        return parse_show_existing_frame(&mut reader, seq, ref_state);
    }

    let layer = Layer {
        temporal_id,
        spatial_id,
    };
    let prelude = read_frame_prelude(&mut reader, seq, layer)?;
    let refs = read_size_and_refs(&mut reader, seq, &SizeAndRefsInput::new(&prelude))?;
    let disable_frame_end_update_cdf =
        seq.reduced_still_picture_header || prelude.disable_cdf_update || reader.read_bit()?;
    let tiles = read_tile_info(&mut reader, seq, refs.size.width, refs.size.height)?;
    let quantizer = read_quantizer_section(
        &mut reader,
        seq,
        ref_state,
        &QuantizerInput::new(&prelude, &refs),
    )?;
    let tools = read_coding_tools(
        &mut reader,
        seq,
        ref_state,
        &CodingToolsInput::new(&prelude, &refs, &quantizer),
    )?;

    let ref_scaled = ref_scaled_flags(ref_state, &refs);
    refresh_ref_slots(
        ref_state,
        prelude.refresh_frame_flags,
        &SavedFrame::new(&prelude, &refs, &quantizer, &tools),
    );
    Ok(assemble_frame_header(HeaderSections {
        prelude,
        refs,
        disable_frame_end_update_cdf,
        tiles,
        quantizer,
        tools,
        ref_scaled,
        header_size_bits: reader.position(),
        header_size_bytes: header_size_bytes(&reader),
    }))
}

// Test-only items last: the coverage scripts count everything after a file's first
// `#[cfg(test)]` as test code.
#[cfg(test)]
use self::global_motion::{classify_gm_type, GM_TYPE_AFFINE};
#[cfg(test)]
use self::loop_filters::parse_lr_params;
#[cfg(test)]
use self::segmentation::{parse_segmentation_params, MAX_SEGMENTS, SEG_LVL_MAX};
#[cfg(test)]
mod tests;
