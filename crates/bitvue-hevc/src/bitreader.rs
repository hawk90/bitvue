//! Bit-level reader with Exp-Golomb support for HEVC parsing.
//!
//! This module provides a wrapper around the shared BitReader from bitvue_engine
//! with HEVC-specific error mapping and Exp-Golomb support.

use bitvue_engine::{BitReader as CoreBitReader, EngineMappedBitReaderError, WrappedBitReader};

// Re-export emulation prevention function from bitvue_engine for convenience
pub use bitvue_engine::remove_emulation_prevention_bytes;

use crate::error::{HevcError, Result};

impl EngineMappedBitReaderError for HevcError {
    fn from_engine_error(e: bitvue_engine::BitvueError) -> Self {
        match e {
            bitvue_engine::BitvueError::UnexpectedEof(pos) => HevcError::UnexpectedEof(pos),
            _ => HevcError::InvalidData(e.to_string()),
        }
    }
}

/// HEVC-specific bit reader wrapper
///
/// This wraps the core BitReader and provides HEVC-specific error mapping.
pub struct BitReader<'a> {
    inner: WrappedBitReader<'a, HevcError>,
}

impl<'a> BitReader<'a> {
    /// Create a new bit reader from a byte slice.
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            inner: WrappedBitReader::new(data),
        }
    }

    /// Get the inner reader
    pub fn inner(&self) -> &CoreBitReader<'a> {
        self.inner.inner()
    }

    /// Get mutable access to the inner reader
    pub fn inner_mut(&mut self) -> &mut CoreBitReader<'a> {
        self.inner.inner_mut()
    }

    /// Get current bit position.
    pub fn position(&self) -> u64 {
        self.inner.position()
    }

    /// Get remaining bits.
    pub fn remaining_bits(&self) -> u64 {
        self.inner.remaining_bits()
    }

    /// Check if more data is available.
    pub fn has_more_data(&self) -> bool {
        self.inner.has_more()
    }

    /// Read a single bit.
    pub fn read_bit(&mut self) -> Result<bool> {
        self.inner.read_bit_mapped()
    }

    /// Read up to 32 bits.
    pub fn read_bits(&mut self, n: u8) -> Result<u32> {
        self.inner.read_bits_mapped(n)
    }

    /// Read up to 64 bits.
    pub fn read_bits_u64(&mut self, n: u8) -> Result<u64> {
        self.inner.read_bits_u64_mapped(n)
    }

    /// Read a single byte (must be byte-aligned).
    pub fn read_byte(&mut self) -> Result<u8> {
        self.inner.read_byte_mapped()
    }

    /// Skip n bits.
    pub fn skip_bits(&mut self, n: u64) -> Result<()> {
        self.inner.skip_bits_mapped(n)
    }

    /// Align to byte boundary.
    pub fn byte_align(&mut self) {
        self.inner.byte_align();
    }

    /// Check if currently byte-aligned.
    pub fn is_byte_aligned(&self) -> bool {
        self.inner.is_byte_aligned()
    }

    // =========================================================================
    // Exp-Golomb coded values (used extensively in H.264/HEVC/VVC)
    // =========================================================================

    /// Read unsigned Exp-Golomb coded value (ue(v)).
    /// Format: [M zeros][1][INFO]
    /// Value = 2^M + INFO - 1
    ///
    /// This uses the ExpGolombReader trait from bitvue_engine.
    pub fn read_ue(&mut self) -> Result<u32> {
        self.inner.read_ue_mapped()
    }

    /// Read signed Exp-Golomb coded value (se(v)).
    /// Derived from ue(v): se = (-1)^(k+1) * ceil(k/2)
    ///
    /// This uses the ExpGolombReader trait from bitvue_engine.
    pub fn read_se(&mut self) -> Result<i32> {
        self.inner.read_se_mapped()
    }

    /// Read u(n) - fixed-length unsigned integer.
    pub fn read_u(&mut self, n: u8) -> Result<u32> {
        self.read_bits(n)
    }

    /// Read f(n) - fixed-pattern bit string (same as u(n) for parsing).
    pub fn read_f(&mut self, n: u8) -> Result<u32> {
        self.read_bits(n)
    }

    /// ue(v) that must be at most `max`: "`name` `v` exceeds maximum `max`" otherwise.
    pub(crate) fn read_ue_at_most(&mut self, name: &str, max: u32) -> Result<u32> {
        let v = self.read_ue()?;
        if v > max {
            return Err(HevcError::InvalidData(format!(
                "{} {} exceeds maximum {}",
                name, v, max
            )));
        }
        Ok(v)
    }

    /// u(`bits`) that must be at most `max`, with the message of [`Self::read_ue_at_most`].
    pub(crate) fn read_u_at_most(&mut self, bits: u8, name: &str, max: u32) -> Result<u32> {
        let v = self.read_bits(bits)?;
        if v > max {
            return Err(HevcError::InvalidData(format!(
                "{} {} exceeds maximum {}",
                name, v, max
            )));
        }
        Ok(v)
    }

    /// se(v) that must lie in `min..=max`: "`name` `v` outside `min`..=`max`" otherwise.
    pub(crate) fn read_se_in(&mut self, name: &str, min: i32, max: i32) -> Result<i32> {
        let v = self.read_se()?;
        if !(min..=max).contains(&v) {
            return Err(HevcError::InvalidData(format!(
                "{} {} outside {}..={}",
                name, v, min, max
            )));
        }
        Ok(v)
    }

    // =========================================================================
    // HEVC-specific reading
    // =========================================================================

    /// Read RBSP trailing bits (used to verify end of NAL unit).
    pub fn read_rbsp_trailing_bits(&mut self) -> Result<()> {
        // rbsp_stop_one_bit (should be 1)
        let stop_bit = self.read_bit()?;
        if !stop_bit {
            return Err(HevcError::InvalidData(
                "Expected rbsp_stop_one_bit to be 1".to_string(),
            ));
        }
        // rbsp_alignment_zero_bits (all zeros until byte-aligned)
        while !self.is_byte_aligned() {
            let zero_bit = self.read_bit()?;
            if zero_bit {
                return Err(HevcError::InvalidData(
                    "Expected rbsp_alignment_zero_bit to be 0".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// more_rbsp_data() (7.2): true if a bit other than the rbsp_stop_one_bit (the last 1 bit of
    /// the RBSP; trailing zero bytes and cabac_zero_words after it are ignored) is left.
    pub fn more_rbsp_data(&self) -> bool {
        self.inner.more_rbsp_data()
    }

    /// rbsp_trailing_bits() (7.3.2.11) at the current position: the syntax structure `what` was
    /// read to its last bit and only its rbsp_stop_one_bit and zero bits follow. Otherwise an
    /// `InvalidData` error names `what`, the end position and the stop bit position, so a parser
    /// that skipped or over-read an element fails instead of returning misaligned values.
    pub fn expect_rbsp_trailing_bits(&self, what: &str) -> Result<()> {
        self.inner
            .expect_rbsp_trailing_bits_with(what, HevcError::InvalidData)
    }

    /// Peek at next n bits without consuming them.
    pub fn peek_bits(&self, n: u8) -> Result<u32> {
        self.inner.peek_bits_mapped(n)
    }
}

/// The extension_data_flag bits of a parameter set (vps_extension_data_flag,
/// sps_extension_data_flag, pps_extension_data_flag): every bit from the reader's position up to
/// the rbsp_stop_one_bit, the last bit equal to 1 of the RBSP (more_rbsp_data(), 7.2). Nothing is
/// read when the reader is at or past it.
pub(crate) fn read_extension_data_flags(reader: &mut BitReader) -> Result<Vec<bool>> {
    let mut flags = Vec::new();
    while reader.more_rbsp_data() {
        flags.push(reader.read_bit()?);
    }
    Ok(flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_read_bits() {
        let data = [0b10110100, 0b11001010];
        let mut reader = BitReader::new(&data);

        assert!(reader.read_bit().unwrap());
        assert!(!reader.read_bit().unwrap());
        assert_eq!(reader.read_bits(3).unwrap(), 0b110);
        assert_eq!(reader.read_bits(4).unwrap(), 0b1001);
    }

    #[test]
    fn test_read_ue() {
        // ue(0) = 1 (single bit)
        let data = [0b10000000];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_ue().unwrap(), 0);

        // ue(1) = 010 = 2^1 - 1 + 0 = 1
        let data = [0b01000000];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_ue().unwrap(), 1);

        // ue(2) = 011 = 2^1 - 1 + 1 = 2
        let data = [0b01100000];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_ue().unwrap(), 2);

        // ue(3) = 00100 = 2^2 - 1 + 0 = 3
        let data = [0b00100000];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_ue().unwrap(), 3);
    }

    #[test]
    fn test_read_se() {
        // se(0) = ue(0) -> 0
        let data = [0b10000000];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_se().unwrap(), 0);

        // se(1) = ue(1) -> +1
        let data = [0b01000000];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_se().unwrap(), 1);

        // se(-1) = ue(2) -> -1
        let data = [0b01100000];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_se().unwrap(), -1);
    }

    #[test]
    fn test_emulation_prevention() {
        let data = [0x00, 0x00, 0x03, 0x01, 0x00, 0x00, 0x03, 0x02];
        let result = remove_emulation_prevention_bytes(&data);
        assert_eq!(result, vec![0x00, 0x00, 0x01, 0x00, 0x00, 0x02]);
    }
}
