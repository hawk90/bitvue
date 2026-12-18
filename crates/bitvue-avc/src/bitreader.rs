//! Bit-level reader for H.264/AVC parsing.
//!
//! This module provides a wrapper around the shared BitReader from bitvue_engine
//! with AVC-specific error mapping and Exp-Golomb support.

use bitvue_engine::{BitReader as CoreBitReader, BlanketBitReaderError, WrappedBitReader};

// Re-export emulation prevention function from bitvue_engine for convenience
pub use bitvue_engine::remove_emulation_prevention_bytes;

use crate::error::{AvcError, Result};

impl BlanketBitReaderError for AvcError {
    fn not_enough_data(expected: usize) -> Self {
        AvcError::NotEnoughData { expected, got: 0 }
    }
}

/// AVC-specific bit reader wrapper
///
/// This wraps the core BitReader and provides AVC-specific error mapping.
pub struct BitReader<'a> {
    inner: WrappedBitReader<'a, AvcError>,
}

impl<'a> BitReader<'a> {
    /// Create a new bit reader.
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

    /// Check if more data is available.
    ///
    /// For RBSP (Raw Byte Sequence Payload) purposes, returns true when:
    /// - There are remaining bits to read, OR
    /// - At byte boundary with 0 remaining bits (to allow checking for trailing bits)
    pub fn has_more_data(&self) -> bool {
        self.inner.remaining_bits() > 0
            || (self.inner.remaining_bits() == 0 && self.inner.is_byte_aligned())
    }

    /// Get remaining bits.
    pub fn remaining_bits(&self) -> usize {
        self.inner.remaining_bits() as usize
    }

    /// Get current bit position.
    pub fn bit_position(&self) -> usize {
        self.inner.position() as usize
    }

    /// Read a single bit.
    pub fn read_bit(&mut self) -> Result<bool> {
        self.inner.read_bit_blanket()
    }

    /// Read n bits as u32.
    pub fn read_bits(&mut self, n: u8) -> Result<u32> {
        self.inner.read_bits_blanket(n)
    }

    /// Read n bits as u64.
    pub fn read_bits_u64(&mut self, n: u8) -> Result<u64> {
        self.inner.read_bits_u64_blanket(n)
    }

    /// Read unsigned Exp-Golomb coded value.
    ///
    /// This uses the ExpGolombReader trait from bitvue_engine.
    pub fn read_ue(&mut self) -> Result<u32> {
        self.inner.read_ue_blanket()
    }

    /// Read signed Exp-Golomb coded value.
    ///
    /// This uses the ExpGolombReader trait from bitvue_engine.
    pub fn read_se(&mut self) -> Result<i32> {
        self.inner.read_se_blanket()
    }

    /// Read a flag (single bit as bool).
    pub fn read_flag(&mut self) -> Result<bool> {
        self.read_bit()
    }

    /// Skip n bits.
    pub fn skip_bits(&mut self, n: usize) -> Result<()> {
        self.inner.skip_bits_blanket(n as u64)
    }

    /// Align to byte boundary.
    pub fn byte_align(&mut self) {
        self.inner.byte_align();
    }

    /// Check if byte aligned.
    pub fn is_byte_aligned(&self) -> bool {
        self.inner.is_byte_aligned()
    }

    /// more_rbsp_data() (7.2): true if a bit other than the rbsp_stop_one_bit (the last 1 bit of
    /// the RBSP; trailing zero bytes and cabac_zero_words after it are ignored) is left.
    pub fn more_rbsp_data(&self) -> bool {
        self.inner.more_rbsp_data()
    }

    /// rbsp_trailing_bits() (7.3.2.11) at the current position: the syntax structure `what` was
    /// read to its last bit and only its rbsp_stop_one_bit and zero bits follow. Otherwise an
    /// error built by `err` names `what`, the end position and the stop bit position, so a parser
    /// that skipped or over-read an element fails instead of returning misaligned values.
    pub fn expect_rbsp_trailing_bits(&self, what: &str, err: fn(String) -> AvcError) -> Result<()> {
        self.inner.expect_rbsp_trailing_bits_with(what, err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_read_bits() {
        let data = [0b10110100, 0b01010101];
        let mut reader = BitReader::new(&data);

        assert_eq!(reader.read_bits(1).unwrap(), 1);
        assert_eq!(reader.read_bits(2).unwrap(), 0b01);
        assert_eq!(reader.read_bits(3).unwrap(), 0b101);
        assert_eq!(reader.read_bits(2).unwrap(), 0b00);
    }

    #[test]
    fn test_read_ue() {
        // 1 -> codeword 1 (binary: 1)
        // 0 -> codeword 010 (binary: 010)
        let data = [0b10100000];
        let mut reader = BitReader::new(&data);

        assert_eq!(reader.read_ue().unwrap(), 0); // codeword: 1
        assert_eq!(reader.read_ue().unwrap(), 1); // codeword: 010
    }

    #[test]
    fn test_remove_emulation_prevention() {
        let data = [0x00, 0x00, 0x03, 0x01, 0x00, 0x00, 0x03, 0x02];
        let result = remove_emulation_prevention_bytes(&data);
        assert_eq!(result, vec![0x00, 0x00, 0x01, 0x00, 0x00, 0x02]);
    }
}
