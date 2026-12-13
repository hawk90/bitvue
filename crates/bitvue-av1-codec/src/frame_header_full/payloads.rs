//! Finding the frame headers of an IVF packet, and threading [`RefFrameState`] over the packets
//! before a given one.

use super::*;

/// Finds the Frame/FrameHeader OBU's payload within one IVF chunk's OBU-container bytes -- an
/// IVF chunk is a Temporal Delimiter followed by the real Frame/FrameHeader OBU (and, for
/// `Frame` OBUs, tile group data appended after the header within the same OBU). Mirrors
/// `bitvue-indexer`'s private `find_frame_obu` (not reused directly -- that function returns the
/// whole `ObuWithOffset`, used there for `ref_frame_idx`/`base_q_idx` only; this crate's callers
/// need the raw payload slice to hand to [`parse_frame_header_full`]).
pub fn find_frame_header_payload(chunk_data: &[u8]) -> Option<std::sync::Arc<[u8]>> {
    find_frame_header_payloads(chunk_data).into_iter().next()
}

/// Every Frame/FrameHeader OBU payload of one IVF chunk, in decode order. A temporal unit can
/// carry several frames (a hidden ARF followed by the shown frame, as the real fixture's IVF
/// chunk 1 does); each one updates the reference slots, so state threading must visit all of
/// them, not only the first.
pub fn find_frame_header_payloads(chunk_data: &[u8]) -> Vec<std::sync::Arc<[u8]>> {
    let mut iter = crate::obu::ObuIterator::new(chunk_data);
    let mut payloads = Vec::new();
    while let Some(Ok(found)) = iter.next_obu_with_offset() {
        if matches!(
            found.obu.header.obu_type,
            crate::obu::ObuType::Frame | crate::obu::ObuType::FrameHeader
        ) {
            payloads.push(std::sync::Arc::clone(&found.obu.payload));
        }
    }
    payloads
}

/// Threads `RefFrameState` sequentially across frames `[0, frame_index)` -- NOT including
/// `frame_index` itself -- returning the state as it stood immediately before `frame_index`'s
/// own header would be parsed. This is the state every `bitvue-sidecar` per-frame command needs
/// to correctly reach `frame_index` via [`crate::overlay_extraction::ParsedFrame::
/// parse_with_ref_state`] (its `tile_data` slicing depends on `skip_mode_params()`'s presence
/// bit, spec 5.9.22, which in turn depends on real per-slot order hints -- see that method's
/// doc) or via a direct [`parse_frame_header_full`] call for `frame_index`'s own header fields
/// (the pattern the sidecar's `av1_displayed` scan follows). A `show_existing_frame` of a key frame
/// refreshes every slot here too, since [`parse_frame_header_full`] applies it (#943).
pub fn thread_ref_state_before(
    frames: &[crate::ivf::IvfFrame],
    seq: &SequenceHeader,
    frame_index: usize,
) -> std::result::Result<RefFrameState, BitvueError> {
    let mut ref_state = RefFrameState::new();
    for frame in frames.iter().take(frame_index) {
        let payloads = find_frame_header_payloads(&frame.data);
        if payloads.is_empty() {
            return Err(BitvueError::InvalidData(
                "frame has no Frame/FrameHeader OBU".to_string(),
            ));
        }
        for payload in payloads {
            parse_frame_header_full(&payload, seq, &mut ref_state)?;
        }
    }
    Ok(ref_state)
}
