//! The header of a `show_existing_frame = 1` frame (spec 5.9.2), split out of
//! `parse_frame_header_full`.

use super::*;
use crate::frame_header::unparsed_header;

/// Everything after `show_existing_frame = 1`: the slot to show, and a header with the shown
/// frame's type, order hint and film grain and every other field at its default. `reader` is
/// positioned right after the flag.
///
/// `frame_type = RefFrameType[frame_to_show_map_idx]` (spec 5.9.2); a slot no parsed frame has
/// refreshed gives [`FrameType::Unknown`] (a conforming stream never shows one). Showing a key
/// frame refreshes every slot with it (`refresh_frame_flags = allFrames`, spec 5.9.2 and the
/// reference frame update process of 7.20/7.21), which `ref_state` gets here, so every consumer
/// threading it sees the refresh. `refresh_frame_flags` itself stays `None`, as before.
pub(super) fn parse_show_existing_frame(
    reader: &mut BitReader,
    seq: &SequenceHeader,
    ref_state: &mut RefFrameState,
) -> Result<FrameHeader> {
    let frame_to_show_map_idx = reader.read_bits(3)?;
    let frame_presentation_time = read_temporal_point_info(reader, seq)?;
    if seq.frame_id_numbers_present {
        reader.read_bits_u64(frame_id_len(seq))?; // display_frame_id
    }
    let slot = frame_to_show_map_idx as usize;
    let frame_type = ref_state.frame_type[slot].unwrap_or(FrameType::Unknown);
    if frame_type == FrameType::Key {
        ref_state.copy_slot_to_all(slot);
    }
    Ok(FrameHeader {
        frame_type,
        show_existing_frame: true,
        frame_to_show_map_idx: Some(frame_to_show_map_idx as u8),
        frame_presentation_time,
        // Whole bytes only, unlike every other header's `header_size_bytes` (no tile data
        // follows, so nothing slices on it).
        header_size_bytes: reader.byte_position(),
        header_size_bits: reader.position(),
        // The shown frame's OrderHint (spec 7.21's load process) is the slot's.
        order_hint: ref_state.ref_order_hint[slot],
        // `load_grain_params(frame_to_show_map_idx)`.
        film_grain: ref_state.film_grain[slot].clone(),
        ..unparsed_header()
    })
}

#[cfg(test)]
#[path = "show_existing_test.rs"]
mod show_existing_test;
