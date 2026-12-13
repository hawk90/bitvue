//! The temporal layer of an IVF packet, read from its OBU headers.

use crate::bitreader::BitReader;
use crate::leb128::decode_uleb128;
use crate::obu::parse_obu_header;

/// Extract temporal_id from frame data: the id in the extension of the first Frame or Frame Header
/// OBU, walking the OBUs of the temporal unit (a real one starts with a temporal delimiter, and
/// often a sequence header, before the frame). `None` when there is no such OBU or the walk cannot
/// continue (malformed header, missing or oversized size field).
pub(super) fn extract_temporal_id_from_frame(frame_data: &[u8]) -> Option<u8> {
    use crate::obu::ObuType;

    let mut pos = 0usize;

    while pos < frame_data.len() {
        let rest = &frame_data[pos..];
        let obu_header = parse_obu_header(&mut BitReader::new(rest)).ok()?;

        // Look for frame header OBU (type 3) or frame OBU (type 6)
        if obu_header.obu_type == ObuType::FrameHeader || obu_header.obu_type == ObuType::Frame {
            return Some(obu_header.temporal_id);
        }

        // Without a size field the OBU runs to the end of the unit, so nothing follows it.
        if !obu_header.has_size {
            break;
        }
        // obu_size is LEB128 and counts the bytes after itself.
        let (obu_size, size_len) = decode_uleb128(rest.get(obu_header.header_size..)?).ok()?;
        pos = pos
            .checked_add(obu_header.header_size)?
            .checked_add(size_len)?
            .checked_add(usize::try_from(obu_size).ok()?)?;
    }

    None
}
