//! [`get_frame_syntax`]: one unit's syntax tree, parsed on demand.

#[cfg(doc)]
use crate::index_stream;
use crate::indexed_codec;
use crate::ivf_av1::find_frame_obu;
use bitvue_av1_codec::parse_obu_syntax;
use bitvue_engine::{Core, StreamId, SyntaxModel};

/// Parses one unit's syntax tree on demand (AV1 only, matching [`index_stream`]'s scope) and
/// writes it into `StreamState.syntax` -- `Core::handle_command`'s `SelectBitRange` handler
/// already does an on-demand nearest-node lookup against whatever `.syntax` holds, so this is
/// what actually makes that lookup meaningful instead of always empty. Returns the parsed model
/// directly (not events) since the caller (the sidecar's `get_frame_syntax` command) needs the
/// tree data itself, not just a "something changed" notification -- matches `get_hex_range`'s
/// data-returning shape rather than `index_stream`'s event-emitting one.
///
/// Requires [`index_stream`] to have already run for this stream (needs `.units` to look up the
/// unit's byte range) -- returns a plain error string, not a panic, if it hasn't.
pub fn get_frame_syntax(
    core: &Core,
    stream: StreamId,
    frame_index: usize,
) -> Result<SyntaxModel, String> {
    let (byte_cache, unit_offset, unit_size, codec) = {
        let stream_state = core.get_stream(stream);
        let state = stream_state.read();
        let codec = indexed_codec(&state);
        let unit = state
            .units
            .as_ref()
            .and_then(|m| m.units.iter().find(|u| u.frame_index == Some(frame_index)))
            .ok_or_else(|| {
                format!(
                    "No unit found for frame_index {frame_index} -- has index_stream run for this stream?"
                )
            })?;
        let byte_cache = state
            .byte_cache
            .clone()
            .ok_or_else(|| "No file open for this stream".to_string())?;
        (byte_cache, unit.offset, unit.size, codec)
    };

    if codec != "av1" {
        return Err(format!(
            "Syntax parsing is only implemented for AV1 so far (this stream's codec: {codec:?})"
        ));
    }

    // unit_offset/unit_size cover the full IVF chunk (12-byte chunk header + OBU-container
    // payload, see index_ivf_av1's UnitNode construction) -- skip the chunk header to get the
    // raw OBU-container bytes.
    if unit_size <= 12 {
        return Err(format!(
            "Unit at offset {unit_offset} is too small to contain OBU data"
        ));
    }
    let chunk_offset = unit_offset + 12;
    let chunk_len = unit_size - 12;
    let chunk_bytes = byte_cache
        .read_range(chunk_offset, chunk_len)
        .map_err(|e| format!("Failed to read OBU bytes: {e}"))?;

    // An IVF chunk isn't one OBU -- it's typically a Temporal Delimiter followed by the actual
    // Frame/FrameHeader OBU (an earlier version of this function assumed byte 0 was the frame
    // header directly, which parsed the TD's leftover bytes instead; see find_frame_obu's doc).
    let found = find_frame_obu(chunk_bytes)
        .ok_or_else(|| "No Frame/FrameHeader OBU found in this unit's chunk".to_string())?;
    let obu_bytes = &chunk_bytes[found.offset..found.offset + found.consumed];
    // parse_obu_syntax's global_offset is a BIT offset from file start (see
    // TrackedBitReader::new's doc), not a byte offset -- matches the CLI's analyze.rs convention
    // ((offset * 8) as u64), here applied to the found OBU's own absolute file offset (chunk
    // start + its offset within the chunk), not the chunk's own start.
    let obu_file_offset = chunk_offset + found.offset as u64;
    let model = parse_obu_syntax(obu_bytes, frame_index, obu_file_offset * 8)
        .map_err(|e| format!("Failed to parse OBU syntax: {e}"))?;

    {
        let stream_state = core.get_stream(stream);
        let mut state = stream_state.write();
        state.syntax = Some(model.clone());
    }

    Ok(model)
}
