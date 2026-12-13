//! Emulation prevention byte removal (H.264 / H.265 / H.266 NAL unit payloads).

/// Removes emulation prevention bytes from H.264/AVC, H.265/HEVC, and H.266/VVC bitstreams.
///
/// In these codecs, the byte sequence `0x00 0x00 0x03` is used to prevent
/// accidental emulation of start codes (`0x00 0x00 0x01`) in the bitstream.
/// This function removes those `0x03` bytes to restore the original data.
///
/// # Arguments
///
/// * `data` - The raw bitstream data that may contain emulation prevention bytes
///
/// # Returns
///
/// A new `Vec<u8>` with emulation prevention bytes removed
///
/// # Limits
///
/// For inputs > 50MB, returns a copy of the input as-is (no processing).
/// This prevents excessive memory allocation for maliciously large inputs.
/// Callers should process large inputs in chunks or use streaming parsers.
///
/// # Example
///
/// ```
/// use bitvue_engine::remove_emulation_prevention_bytes;
///
/// let raw = [0x00, 0x00, 0x03, 0x01, 0xFF];
/// let cleaned = remove_emulation_prevention_bytes(&raw);
/// assert_eq!(cleaned, vec![0x00, 0x00, 0x01, 0xFF]);
/// ```
pub fn remove_emulation_prevention_bytes(data: &[u8]) -> Vec<u8> {
    // Maximum size to prevent DoS via large inputs
    const MAX_EMULATION_PREVENTION_INPUT: usize = 50 * 1024 * 1024; // 50MB

    if data.len() > MAX_EMULATION_PREVENTION_INPUT {
        // For very large inputs, return a copy as-is (caller should handle differently)
        // NOTE: This still allocates. For large inputs, callers should use streaming
        // parsers or process in chunks. Future version may return Result to allow
        // proper error handling.
        return data.to_vec();
    }

    let mut result = Vec::with_capacity(data.len());
    let mut i = 0;

    while i < data.len() {
        if i + 2 < data.len() && data[i] == 0x00 && data[i + 1] == 0x00 && data[i + 2] == 0x03 {
            // Found emulation prevention byte (0x00 0x00 0x03)
            // Output only the two 0x00 bytes, skip the 0x03
            result.push(0x00);
            result.push(0x00);
            i += 3;
        } else {
            result.push(data[i]);
            i += 1;
        }
    }

    result
}
