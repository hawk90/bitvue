//! Bit-level reader with Exp-Golomb support for VVC parsing.
//!
//! VVC uses the same bit reading conventions as HEVC:
//! - Bits are read MSB-first (big-endian bit order)
//! - Exp-Golomb coding for variable-length values
//!
//! This module provides a wrapper around the shared BitReader from bitvue_engine
//! with VVC-specific error mapping and Exp-Golomb support.

use bitvue_engine::{BitReader as CoreBitReader, EngineMappedBitReaderError, WrappedBitReader};

// Re-export emulation prevention function from bitvue_engine for convenience
pub use bitvue_engine::remove_emulation_prevention_bytes;

use crate::error::{Result, VvcError};

impl EngineMappedBitReaderError for VvcError {
    fn from_engine_error(e: bitvue_engine::BitvueError) -> Self {
        match e {
            bitvue_engine::BitvueError::UnexpectedEof(pos) => VvcError::UnexpectedEof(pos),
            _ => VvcError::InvalidData(e.to_string()),
        }
    }
}

/// VVC-specific bit reader wrapper
///
/// This wraps the core BitReader and provides VVC-specific error mapping.
pub struct BitReader<'a> {
    inner: WrappedBitReader<'a, VvcError>,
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

    /// Read a single byte.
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
    // Exp-Golomb coded values
    // =========================================================================

    /// Read unsigned Exp-Golomb coded value (ue(v)).
    ///
    /// This uses the ExpGolombReader trait from bitvue_engine.
    pub fn read_ue(&mut self) -> Result<u32> {
        self.inner.read_ue_mapped()
    }

    /// Read signed Exp-Golomb coded value (se(v)).
    ///
    /// This uses the ExpGolombReader trait from bitvue_engine.
    pub fn read_se(&mut self) -> Result<i32> {
        self.inner.read_se_mapped()
    }

    /// Read u(n) - fixed-length unsigned integer.
    pub fn read_u(&mut self, n: u8) -> Result<u32> {
        self.read_bits(n)
    }

    /// Read f(n) - fixed-pattern bit string.
    pub fn read_f(&mut self, n: u8) -> Result<u32> {
        self.read_bits(n)
    }

    /// Read RBSP trailing bits.
    pub fn read_rbsp_trailing_bits(&mut self) -> Result<()> {
        let stop_bit = self.read_bit()?;
        if !stop_bit {
            return Err(VvcError::InvalidData(
                "Expected rbsp_stop_one_bit to be 1".to_string(),
            ));
        }
        while !self.is_byte_aligned() {
            let zero_bit = self.read_bit()?;
            if zero_bit {
                return Err(VvcError::InvalidData(
                    "Expected rbsp_alignment_zero_bit to be 0".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Check for more RBSP data.
    pub fn more_rbsp_data(&self) -> bool {
        self.has_more_data() && self.remaining_bits() > 0
    }

    /// Peek at next n bits without consuming them.
    pub fn peek_bits(&self, n: u8) -> Result<u32> {
        self.inner.peek_bits_mapped(n)
    }

    /// ue(v) whose value must lie in `min..=max` (a semantics range check); `name` is the
    /// syntax element for the error message.
    pub fn read_ue_in(&mut self, name: &str, min: u32, max: u32) -> Result<u32> {
        let v = self.read_ue()?;
        check_range(name, i64::from(v), i64::from(min), i64::from(max))?;
        Ok(v)
    }

    /// se(v) whose value must lie in `min..=max`.
    pub fn read_se_in(&mut self, name: &str, min: i32, max: i32) -> Result<i32> {
        let v = self.read_se()?;
        check_range(name, i64::from(v), i64::from(min), i64::from(max))?;
        Ok(v)
    }

    /// u(n) whose value must lie in `min..=max`.
    pub fn read_u_in(&mut self, name: &str, n: u8, min: u32, max: u32) -> Result<u32> {
        let v = self.read_bits(n)?;
        check_range(name, i64::from(v), i64::from(min), i64::from(max))?;
        Ok(v)
    }

    /// `byte_alignment()` (H.266 7.3.2.22): one bit equal to 1, then zero bits up to the next
    /// byte boundary.
    pub fn read_byte_alignment(&mut self) -> Result<()> {
        if !self.read_bit()? {
            return Err(VvcError::InvalidData(
                "byte_alignment_bit_equal_to_one is 0".to_string(),
            ));
        }
        self.read_zero_bits_to_byte_boundary("byte_alignment_bit_equal_to_zero")
    }

    /// Zero bits up to the next byte boundary (alignment bits that shall be 0).
    pub fn read_zero_bits_to_byte_boundary(&mut self, name: &str) -> Result<()> {
        while !self.is_byte_aligned() {
            if self.read_bit()? {
                return Err(VvcError::InvalidData(format!("{name} is 1")));
            }
        }
        Ok(())
    }

    /// `rbsp_trailing_bits()` at the current position and nothing but zero bits after it: the
    /// syntax structure was read to its last bit (H.266 7.3.2.21).
    pub fn expect_rbsp_trailing_bits(&self, data: &[u8], what: &str) -> Result<()> {
        match rbsp_stop_bit_position(data) {
            Some(stop) if stop == self.position() => Ok(()),
            Some(stop) => Err(VvcError::InvalidData(format!(
                "{what}: syntax ends at bit {} but rbsp_stop_one_bit is at bit {stop}",
                self.position()
            ))),
            None => Err(VvcError::InvalidData(format!(
                "{what}: no rbsp_stop_one_bit"
            ))),
        }
    }

    /// `more_rbsp_data()` (H.266 7.2): a bit other than the rbsp_stop_one_bit is left.
    pub fn more_rbsp_data_in(&self, data: &[u8]) -> bool {
        rbsp_stop_bit_position(data).is_some_and(|stop| self.position() < stop)
    }
}

/// Bit position of the last bit equal to 1 in `data` (the rbsp_stop_one_bit of an RBSP whose
/// trailing zero bytes are ignored), or `None` when every bit is 0.
pub fn rbsp_stop_bit_position(data: &[u8]) -> Option<u64> {
    let (i, byte) = data.iter().enumerate().rev().find(|(_, b)| **b != 0)?;
    Some(i as u64 * 8 + 7 - u64::from(byte.trailing_zeros()))
}

/// Range check of a decoded syntax element value.
pub fn check_range(name: &str, v: i64, min: i64, max: i64) -> Result<()> {
    if v < min || v > max {
        return Err(VvcError::InvalidData(format!(
            "{name} {v} out of range {min}..={max}"
        )));
    }
    Ok(())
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
        // ue(0) = 1
        let data = [0b10000000];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_ue().unwrap(), 0);

        // ue(1) = 010
        let data = [0b01000000];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_ue().unwrap(), 1);

        // ue(2) = 011
        let data = [0b01100000];
        let mut reader = BitReader::new(&data);
        assert_eq!(reader.read_ue().unwrap(), 2);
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
