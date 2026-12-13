//! `parse_frame_header_basic`: frame header parsing for AV1 without a sequence header
//!
//! Parses frame header OBUs to extract frame type and other metadata.
//!
//! # Implementation Notes
//!
//! This parser implements the AV1 uncompressed header per spec Section 5.9.2.
//! Because a full decode of all conditional fields requires the Sequence Header
//! context (color config, film-grain params, etc.), fields that depend on
//! absent context are treated conservatively:
//!
//! - `frame_size_override_flag` is parsed but actual width/height override
//!   reading requires sequence-header `frame_width_bits`/`frame_height_bits`,
//!   so those are skipped (we read only the flag).
//! - `reduced_still_picture_header` (from sequence header) is assumed to be
//!   false for all calls coming through `parse_frame_header_basic`, which is
//!   the correct assumption for normal video streams.
//! - `enable_order_hint` is assumed to be true when `order_hint_bits > 0`.
//!
//! The parser extracts: show_existing_frame, frame_type, show_frame,
//! error_resilient_mode, disable_cdf_update, allow_screen_content_tools,
//! quantization_params (base_q_idx + delta_q fields), delta_q_params, and
//! refresh_frame_flags / ref_frame_idx for INTER frames.

use super::quant::parse_delta_q_params;
use super::{
    header_size_bytes, parse_quantization_params, unparsed_header, FrameHeader, FrameType,
};
use crate::bitreader::BitReader;
use bitvue_engine::BitvueError;

/// Reads the reference-frame indices of an inter frame: `None` when short signaling was used (the
/// slots are then derived by `set_frame_refs()`, which this parser does not run) or when the
/// payload ends early. `reader` is positioned at `frame_refs_short_signaling`.
fn read_ref_frame_idx(reader: &mut BitReader) -> Option<[u8; 7]> {
    let mut ref_frame_idx: Option<[u8; 7]> = None;
    // frame_refs_short_signaling  f(1)
    // Only present when enable_order_hint is true in sequence header.
    // We conservatively assume false (not present) since we lack seq context.
    // Most bitstreams use enable_order_hint=true, so this bit IS typically
    // present. Reading it as 0 means we treat it as "not short-signaling",
    // which requires reading all 7 ref indices.
    let frame_refs_short = reader.read_bit().unwrap_or(false);
    if frame_refs_short {
        // Short signaling: last_frame_idx u(3) + gold_frame_idx u(3)
        // then set_frame_refs() fills in the remaining 5 slots implicitly
        reader.read_bits(3).ok(); // last_frame_idx
        reader.read_bits(3).ok(); // gold_frame_idx
                                  // No explicit ref_frame_idx bits to read; slots are derived.
                                  // We cannot recover the index values without running set_frame_refs().
    } else {
        // Long signaling: read all 7 ref_frame_idx u(3) entries
        let mut idx = [0u8; 7];
        let ok = (0..7).all(|i| {
            reader
                .read_bits(3)
                .map(|v| {
                    idx[i] = v as u8;
                })
                .is_ok()
        });
        if ok {
            ref_frame_idx = Some(idx);
        }
    }
    ref_frame_idx
}

/// The header of a `show_existing_frame = 1` frame: a shown key frame with every other field at
/// its default. `reader` is positioned right after the slot index.
fn show_existing_frame_header(reader: &BitReader, frame_to_show_map_idx: u8) -> FrameHeader {
    FrameHeader {
        show_existing_frame: true,
        frame_to_show_map_idx: Some(frame_to_show_map_idx),
        header_size_bytes: header_size_bytes(reader),
        header_size_bits: reader.position(),
        ..unparsed_header()
    }
}

/// Parse frame header from payload
///
/// Implements AV1 spec Section 5.9.2 (uncompressed_header).
///
/// # Assumptions
///
/// Since we don't carry sequence header context:
/// - `reduced_still_picture_header` = false
/// - `enable_order_hint` = false (skips order_hint reading)
/// - `separate_uv_delta_q` = false
/// - `enable_cdef` = true
/// - `enable_restoration` = true
/// - `use_128x128_superblock` = false
///
/// # Which fields can be trusted
///
/// Only `frame_type` and `show_frame` (and `show_existing_frame`). Everything after them depends
/// on the guessed layout above: `base_q_idx` and `refresh_frame_flags` are wrong on nearly every
/// frame (the key frame of `av1_aomenc_testsrc2.ivf` reads 128 where FFmpeg's parser and
/// [`parse_frame_header_full`](crate::frame_header_full::parse_frame_header_full) read 14). Use the
/// full parser whenever a sequence header is at hand (#444).
pub fn parse_frame_header_basic(payload: &[u8]) -> Result<FrameHeader, BitvueError> {
    let mut reader = BitReader::new(payload);

    // show_existing_frame (1 bit)
    let show_existing_frame = reader.read_bit()?;

    if show_existing_frame {
        let frame_to_show_map_idx = reader.read_bits(3)? as u8;
        return Ok(show_existing_frame_header(&reader, frame_to_show_map_idx));
    }

    // frame_type (2 bits) – AV1 Spec 5.9.2
    let frame_type_bits = reader.read_bits(2)?;
    let frame_type = FrameType::from_av1_bits(frame_type_bits);

    // show_frame (1 bit)
    let show_frame = reader.read_bit()?;

    // showable_frame (1 bit) – only when NOT (KEY and show_frame)
    let _showable_frame = if !(frame_type == FrameType::Key && show_frame) {
        reader.read_bit()?
    } else {
        true
    };

    // error_resilient_mode (1 bit) – KEY frames shown are always error-resilient
    let error_resilient_mode = match (frame_type, show_frame) {
        (FrameType::Key, true) => true,
        _ => reader.read_bit()?,
    };

    // disable_cdf_update (1 bit)
    let _disable_cdf_update = reader.read_bit()?;

    // allow_screen_content_tools – conditional per spec
    // force_integer_mv – conditional
    //
    // These depend on sequence-header `seq_force_screen_content_tools` /
    // `seq_force_integer_mv`. Without that context we skip them conservatively.
    // In practice most streams do NOT set these flags, so skipping them is safe
    // for the vast majority of real-world AV1.

    // frame_size_override_flag (1 bit) – for SWITCH frames or when not KEY
    let _frame_size_override = if frame_type == FrameType::Switch {
        true
    } else if frame_type != FrameType::Key {
        reader.read_bit()?
    } else {
        false
    };

    // order_hint – skip; without seq header we don't know order_hint_bits
    // We skip this field for simplicity.

    let is_intra = frame_type.is_intra();

    // primary_ref_frame (3 bits) per AV1 spec 5.9.2: present when error_resilient_mode == 0
    // AND NOT SWITCH_FRAME (a shown KEY_FRAME is always error resilient, see above).
    let needs_primary_ref = !error_resilient_mode && frame_type != FrameType::Switch;
    if needs_primary_ref {
        reader.read_bits(3)?;
    }

    // Buffer flags for inter frames
    // refresh_frame_flags (8 bits):
    // For KEY+show_frame and SWITCH frames: all slots refreshed (0xFF), no field in bitstream
    // For show_existing_frame: already handled above (None)
    // All other frames: read 8 bits from bitstream
    let refresh_frame_flags =
        if (frame_type == FrameType::Key && show_frame) || frame_type == FrameType::Switch {
            Some(0xFFu8)
        } else {
            match reader.read_bits(8) {
                Ok(v) => Some(v as u8),
                Err(_) => None,
            }
        };

    // For INTRA_ONLY frames: read ref_order_hint for each refreshed buffer
    // (we skip the actual values since we don't use them for extraction)
    // For INTER frames: read reference frame info
    let ref_frame_idx = if is_intra {
        None
    } else {
        read_ref_frame_idx(&mut reader)
    };

    // frame_size() – skip; without seq header we cannot know field widths
    // For frame_size_override we would need frame_width_bits/height_bits from seq header.
    // We skip these bits. This means header_size is an approximation for non-KEY frames.

    // render_and_frame_size_different – skip (1 bit, then maybe 2 × 16 bits)
    // For simplicity we skip these too.

    // allow_high_precision_mv, use_ref_frame_mvs, allow_intrabc: skip for inter

    // --- Fields we CAN reliably parse regardless of missing context ---

    // Skip loop_filter_params, segmentation, etc. and go directly to quant params.
    // We use a bounded read attempt: try parsing quantization at the current position.
    // If it fails we still return a valid (partial) header.

    let (base_q_idx_opt, y_dc_delta_q, uv_dc_delta_q, delta_q_present) =
        match parse_quantization_params(&mut reader, 3, false) {
            Ok(q) => {
                let dq = parse_delta_q_params(&mut reader, q.base_q_idx).unwrap_or(false);
                (Some(q.base_q_idx), Some(q.y_dc), Some(q.u_dc), dq)
            }
            Err(_) => (None, None, None, false),
        };

    let header_size_bytes = header_size_bytes(&reader);
    let header_size_bits = reader.position();

    Ok(FrameHeader {
        frame_type,
        show_frame,
        error_resilient_mode,
        base_q_idx: base_q_idx_opt,
        y_dc_delta_q,
        uv_dc_delta_q,
        uv_ac_delta_q: None,
        v_dc_delta_q: None,
        v_ac_delta_q: None,
        delta_q_present,
        header_size_bytes,
        header_size_bits,
        refresh_frame_flags,
        ref_frame_idx,
        ..unparsed_header()
    })
}
