//! EBML: element IDs, variable-length integers, element sizes and the string/uint payload readers.

use bitvue_engine::BitvueError;
use std::io::{Cursor, Read};

/// EBML Element IDs (in hex)
pub(super) mod element_id {
    pub const EBML: u32 = 0x1A45DFA3;
    pub const SEGMENT: u32 = 0x18538067;
    pub const INFO: u32 = 0x1549A966;
    pub const TIMESTAMP_SCALE: u32 = 0x2AD7B1;
    pub const DEFAULT_DURATION: u32 = 0x23E383;
    pub const BLOCK_DURATION: u32 = 0x9B;
    pub const REFERENCE_BLOCK: u32 = 0xFB;
    pub const TRACKS: u32 = 0x1654AE6B;
    pub const TRACK_ENTRY: u32 = 0xAE;
    pub const TRACK_NUMBER: u32 = 0xD7;
    pub const TRACK_TYPE: u32 = 0x83;
    pub const CODEC_ID: u32 = 0x86;
    pub const CLUSTER: u32 = 0x1F43B675;
    pub const TIMECODE: u32 = 0xE7;
    pub const SIMPLE_BLOCK: u32 = 0xA3;
    pub const BLOCK_GROUP: u32 = 0xA0;
    pub const BLOCK: u32 = 0xA1;
}

/// Read EBML variable-length integer (VINT)
///
/// Per EBML specification (https://github.com/matroska-org/ebml-specification):
/// - VINT format: [marker] [data bits]
/// - Marker: single '1' bit followed by zero or more '0' bits
/// - Valid marker patterns: 0x80 (1 byte), 0x40 (2 bytes), 0x20 (3 bytes), 0x10 (4 bytes),
///                        0x08 (5 bytes), 0x04 (6 bytes), 0x02 (7 bytes), 0x01 (8 bytes)
/// - Invalid: 0x00 (no marker bit)
/// - Data bits below the marker position can be any value
///
/// Examples:
/// - 0x81 = marker at bit 7, data = 0x01 → 1-byte VINT with value 1
/// - 0x40 = marker at bit 6, data = 0x00 → 2-byte VINT
/// - 0x01 = marker at bit 0, data = 0x00 → 8-byte VINT (valid per EBML spec)
///
/// Element sizes may be 1-8 bytes (muxers write the Segment size, and unknown sizes, as 8-byte
/// VINTs). Element IDs are at most 4 bytes and keep their marker bit; see `read_element_id`.
pub(super) fn read_vint(cursor: &mut Cursor<&[u8]>) -> Result<u64, BitvueError> {
    read_vint_with_len(cursor, 8).map(|(value, _)| value)
}

/// `read_vint` with a caller-chosen maximum length; also returns the VINT's length in bytes.
pub(super) fn read_vint_with_len(
    cursor: &mut Cursor<&[u8]>,
    max_length: usize,
) -> Result<(u64, usize), BitvueError> {
    let mut first_byte = [0u8; 1];
    cursor
        .read_exact(&mut first_byte)
        .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;

    let first = first_byte[0];

    // Find the length marker (first 1 bit from MSB)
    let mut length = 0;
    for i in 0..8 {
        if (first & (0x80 >> i)) != 0 {
            length = i + 1;
            break;
        }
    }

    // Validate VINT length is within EBML specification (1-8 bytes)
    // The only invalid case is 0x00 (no marker bit found)
    // Note: 0x01 is VALID (8-byte VINT with marker at bit position 0)
    if length == 0 {
        return Err(BitvueError::InvalidData(
            "Invalid VINT: no marker bit found (all zeros)".to_string(),
        ));
    }

    if length > max_length {
        return Err(BitvueError::InvalidData(format!(
            "VINT length {} exceeds maximum allowed {}",
            length, max_length
        )));
    }

    // Extract value (remove length marker)
    // For length = 8, the first byte is all marker (0x01), so data bits = 0
    let mut value = if length < 8 {
        (first & (0xFF >> length)) as u64
    } else {
        // length = 8: marker is at bit 0, first byte has no data bits
        0
    };

    // Read remaining bytes
    for _ in 1..length {
        let mut byte = [0u8; 1];
        cursor
            .read_exact(&mut byte)
            .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
        value = (value << 8) | byte[0] as u64;
    }

    Ok((value, length))
}

/// Read an EBML element ID (1-4 bytes). Unlike a size, an ID keeps its length-marker bit:
/// `0x1A45DFA3` is the four bytes `1A 45 DF A3`, so the marker bit that `read_vint` strips is put
/// back (`0xAE` is the one-byte ID `0xAE`, not `0x2E`).
pub(super) fn read_element_id(cursor: &mut Cursor<&[u8]>) -> Result<u32, BitvueError> {
    let (value, length) = read_vint_with_len(cursor, 4)?;
    Ok((value | (1u64 << (7 * length))) as u32)
}

/// Read an EBML element size; `None` is the reserved "unknown size" (every data bit set), which
/// live/streaming muxers write for the Segment and for Clusters.
pub(super) fn read_element_size_or_unknown(
    cursor: &mut Cursor<&[u8]>,
) -> Result<Option<u64>, BitvueError> {
    let (value, length) = read_vint_with_len(cursor, 8)?;
    let all_ones = (1u64 << (7 * length)) - 1;
    Ok((value != all_ones).then_some(value))
}

/// Read an EBML element size for an element that must have a known one.
pub(super) fn read_element_size(cursor: &mut Cursor<&[u8]>) -> Result<u64, BitvueError> {
    read_element_size_or_unknown(cursor)?.ok_or_else(|| {
        BitvueError::InvalidData(
            "element has an unknown size, which is only allowed for Segment and Cluster"
                .to_string(),
        )
    })
}

/// Level-1 elements of a Segment. An unknown-size Cluster ends where the next one of these starts.
pub(super) fn is_segment_child(id: u32) -> bool {
    matches!(
        id,
        element_id::CLUSTER
            | element_id::INFO
            | element_id::TRACKS
            | 0x114D_9B74 // SeekHead
            | 0x1C53_BB6B // Cues
            | 0x1043_A770 // Chapters
            | 0x1254_C367 // Tags
            | 0x1941_A469 // Attachments
    )
}

/// Most children one element may have: a crafted file of many tiny elements must not keep a
/// parser busy without end.
pub(super) const MAX_ELEMENTS_PER_LEVEL: usize = 10_000;

/// Counts the children of one element, refusing more than [`MAX_ELEMENTS_PER_LEVEL`]; `level`
/// names the element in the error.
pub(super) struct ChildCount {
    level: &'static str,
    seen: usize,
}

impl ChildCount {
    pub(super) fn new(level: &'static str) -> Self {
        Self { level, seen: 0 }
    }

    /// Count one more child; an error when the limit was already reached.
    pub(super) fn next(&mut self) -> Result<(), BitvueError> {
        if self.seen >= MAX_ELEMENTS_PER_LEVEL {
            return Err(BitvueError::InvalidData(format!(
                "{} element count exceeded maximum",
                self.level
            )));
        }
        self.seen += 1;
        Ok(())
    }
}

/// Read the header of an element of known size: its ID, its size and the offset where it ends.
pub(super) fn read_element_header(
    cursor: &mut Cursor<&[u8]>,
) -> Result<(u32, u64, u64), BitvueError> {
    let id = read_element_id(cursor)?;
    let size = read_element_size(cursor)?;
    Ok((id, size, cursor.position() + size))
}

/// Read `size` payload bytes of a `what` element, refusing more than `max` of them.
fn read_payload(
    cursor: &mut Cursor<&[u8]>,
    size: usize,
    max: usize,
    what: &str,
) -> Result<Vec<u8>, BitvueError> {
    if size > max {
        return Err(BitvueError::InvalidData(format!(
            "{} size {} exceeds maximum allowed {}",
            what, size, max
        )));
    }
    let mut buf = vec![0u8; size];
    cursor
        .read_exact(&mut buf)
        .map_err(|_| BitvueError::UnexpectedEof(cursor.position()))?;
    Ok(buf)
}

/// Read a string element
pub(super) fn read_string(cursor: &mut Cursor<&[u8]>, size: usize) -> Result<String, BitvueError> {
    const MAX_STRING_SIZE: usize = 1_000_000; // 1MB max string to prevent DoS

    let buf = read_payload(cursor, size, MAX_STRING_SIZE, "String")?;

    // PERFORMANCE: Optimize string allocation
    // Try valid UTF-8 first (zero-copy), fall back to lossy conversion
    let result = if let Ok(valid_str) = std::str::from_utf8(&buf) {
        // Valid UTF-8 - trim nulls and convert to String
        valid_str.trim_end_matches('\0').to_string()
    } else {
        // Invalid UTF-8 - use lossy conversion and trim nulls
        String::from_utf8_lossy(&buf)
            .trim_end_matches('\0')
            .to_string()
    };

    Ok(result)
}

/// Read an unsigned integer element
pub(super) fn read_uint(cursor: &mut Cursor<&[u8]>, size: usize) -> Result<u64, BitvueError> {
    // SECURITY: Validate size to prevent memory exhaustion
    // Unsigned integers in MKV are typically 1-8 bytes
    const MAX_UINT_SIZE: usize = 16; // Allow some margin for edge cases

    let buf = read_payload(cursor, size, MAX_UINT_SIZE, "Uint")?;

    let mut value = 0u64;
    for byte in buf {
        value = (value << 8) | byte as u64;
    }
    Ok(value)
}
