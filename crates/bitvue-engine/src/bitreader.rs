//! Unified bit-level stream reader for codec parsing
//!
//! This module provides a comprehensive BitReader implementation that supports
//! both MSB-first (big-endian) and LSB-first (little-endian) bit reading,
//! used across various video codec standards (AV1, HEVC, VVC, AVC, VP9, etc.).
//!
//! # Architecture
//!
//! - [`BitReader`]: Core MSB-first reader (most codecs)
//! - [`LsbBitReader`]: LSB-first reader (VP9 uncompressed header)
//! - Extension traits for codec-specific operations (Exp-Golomb, UVLC, etc.)
//!
//! # Example
//!
//! ```ignore
//! use bitvue_engine::BitReader;
//!
//! let data = [0b10110100, 0b11110000];
//! let mut reader = BitReader::new(&data);
//!
//! // Read 4 bits (MSB-first): 0b1011
//! let bits = reader.read_bits(4).unwrap();
//! assert_eq!(bits, 0b1011);
//!
//! // Check position (in bits)
//! assert_eq!(reader.position(), 4);
//! ```

mod codes;
mod emulation;
mod lsb;
mod rbsp;
mod wrapped;

pub use codes::{ExpGolombReader, Leb128Reader, UvlcReader};
pub use emulation::remove_emulation_prevention_bytes;
pub use lsb::LsbBitReader;
pub use rbsp::{check_rbsp_trailing_bits, more_rbsp_data, rbsp_stop_bit_position};
pub use wrapped::{BlanketBitReaderError, EngineMappedBitReaderError, WrappedBitReader};

use crate::{BitvueError, Result};

/// Core bit-level reader for MSB-first (big-endian bit order) parsing.
///
/// This is the standard bit reader used by most video codecs:
/// - AV1 (OBU headers, syntax elements)
/// - HEVC/H.265 (NAL units, syntax elements)
/// - VVC/H.266 (NAL units, syntax elements)
/// - AVC/H.264 (NAL units, syntax elements)
/// - MPEG-2 (syntax elements)
/// - AV3 (OBU parsing)
///
/// # Bit Reading Order
///
/// Bits are read MSB-first within each byte. For a byte `0b10110100`:
/// - Bit 0: 1 (MSB, position 7)
/// - Bit 1: 0 (position 6)
/// - Bit 2: 1 (position 5)
/// - Bit 3: 1 (position 4)
/// - Bit 4: 0 (position 3)
/// - Bit 5: 1 (position 2)
/// - Bit 6: 0 (position 1)
/// - Bit 7: 0 (LSB, position 0)
#[derive(Debug, Clone, Copy)]
pub struct BitReader<'a> {
    /// Source data slice
    data: &'a [u8],
    /// Current byte offset
    byte_offset: usize,
    /// Current bit offset within the byte (0-7, MSB first)
    bit_offset: u8,
}

impl<'a> BitReader<'a> {
    /// Creates a new BitReader from a byte slice.
    ///
    /// # Arguments
    ///
    /// * `data` - The data to read from
    #[inline]
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_offset: 0,
            bit_offset: 0,
        }
    }

    /// Returns the current position in bits from the start.
    ///
    /// Uses checked arithmetic to prevent overflow on malicious inputs
    /// (e.g., extremely large byte offsets).
    ///
    /// Returns u64::MAX if the position would overflow (saturation semantics).
    /// This is acceptable for a position getter as overflow indicates an invalid
    /// state that should be caught elsewhere in the parsing pipeline.
    #[inline]
    pub fn position(&self) -> u64 {
        let byte_bits = (self.byte_offset as u64).saturating_mul(8);
        byte_bits.saturating_add(self.bit_offset as u64)
    }

    /// Returns the current byte offset.
    #[inline]
    pub fn byte_position(&self) -> usize {
        self.byte_offset
    }

    /// Returns the number of remaining bits.
    #[inline]
    pub fn remaining_bits(&self) -> u64 {
        if self.byte_offset >= self.data.len() {
            return 0;
        }
        let full_bytes = self.data.len() - self.byte_offset - 1;
        let bits_in_current = 8 - self.bit_offset as u64;
        bits_in_current + (full_bytes as u64) * 8
    }

    /// Returns the number of remaining bytes (partial byte counts as 1).
    #[inline]
    pub fn remaining_bytes(&self) -> usize {
        if self.byte_offset >= self.data.len() {
            0
        } else {
            self.data.len() - self.byte_offset
        }
    }

    /// Returns true if there's more data to read.
    #[inline]
    pub fn has_more(&self) -> bool {
        self.byte_offset < self.data.len()
    }

    /// Reads a single bit (returns true for 1, false for 0).
    ///
    /// # Errors
    ///
    /// Returns [`BitvueError::UnexpectedEof`] if attempting to read beyond data.
    pub fn read_bit(&mut self) -> Result<bool> {
        if self.byte_offset >= self.data.len() {
            return Err(BitvueError::UnexpectedEof(self.position()));
        }

        let byte = self.data[self.byte_offset];
        let bit = (byte >> (7 - self.bit_offset)) & 1;

        self.bit_offset += 1;
        if self.bit_offset == 8 {
            self.bit_offset = 0;
            self.byte_offset += 1;
        }

        Ok(bit == 1)
    }

    /// Reads n bits and returns them as a u32 (MSB first).
    ///
    /// # Arguments
    ///
    /// * `n` - Number of bits to read (1-32)
    ///
    /// # Errors
    ///
    /// - [`BitvueError::UnexpectedEof`] - Not enough data available
    /// - [`BitvueError::Parse`] - n > 32
    #[inline]
    pub fn read_bits(&mut self, n: u8) -> Result<u32> {
        // n <= 32 is checked, so the value fits a u32.
        self.read_msb_bits(n, 32).map(|v| v as u32)
    }

    /// Reads n bits and returns them as a u64 (MSB first).
    ///
    /// # Arguments
    ///
    /// * `n` - Number of bits to read (1-64)
    ///
    /// # Errors
    ///
    /// - [`BitvueError::UnexpectedEof`] - Not enough data available
    /// - [`BitvueError::Parse`] - n > 64
    #[inline]
    pub fn read_bits_u64(&mut self, n: u8) -> Result<u64> {
        self.read_msb_bits(n, 64)
    }

    /// The body of [`Self::read_bits`] and [`Self::read_bits_u64`]: reads `n <= max` bits
    /// (`max <= 64`), a whole byte's worth per step rather than bit by bit. Nothing is consumed
    /// on an error.
    #[inline]
    fn read_msb_bits(&mut self, n: u8, max: u8) -> Result<u64> {
        if n == 0 {
            return Ok(0);
        }
        if n > max {
            return Err(BitvueError::Parse {
                offset: self.position(),
                message: format!(
                    "Cannot read more than {} bits at once, requested {}",
                    max, n
                ),
            });
        }
        if self.remaining_bits() < u64::from(n) {
            return Err(BitvueError::UnexpectedEof(self.position()));
        }

        let mut result: u64 = 0;
        let mut bits_remaining = n;
        while bits_remaining > 0 {
            // How many bits are available in the current byte, and how many to take from it
            let available_in_byte = 8 - self.bit_offset;
            let bits_to_read = bits_remaining.min(available_in_byte);
            // Shift the wanted bits down to the LSB positions (bits_to_read <= 8, no overflow)
            let shift = available_in_byte - bits_to_read;
            let mask = (1u64 << bits_to_read) - 1;
            // In bounds: remaining_bits() >= n was checked above.
            let bits = (u64::from(self.data[self.byte_offset]) >> shift) & mask;
            result = (result << bits_to_read) | bits;

            self.bit_offset += bits_to_read;
            if self.bit_offset == 8 {
                self.bit_offset = 0;
                self.byte_offset += 1;
            }
            bits_remaining -= bits_to_read;
        }
        Ok(result)
    }

    /// Reads a single byte.
    ///
    /// If byte-aligned, uses fast path. Otherwise reads 8 bits.
    pub fn read_byte(&mut self) -> Result<u8> {
        if self.bit_offset == 0 {
            // Byte-aligned, fast path
            if self.byte_offset >= self.data.len() {
                return Err(BitvueError::UnexpectedEof(self.position()));
            }
            let byte = self.data[self.byte_offset];
            self.byte_offset += 1;
            Ok(byte)
        } else {
            // Not byte-aligned, read 8 bits
            self.read_bits(8).map(|v| v as u8)
        }
    }

    /// Reads multiple bytes into a slice.
    pub fn read_bytes(&mut self, buf: &mut [u8]) -> Result<()> {
        for byte in buf.iter_mut() {
            *byte = self.read_byte()?;
        }
        Ok(())
    }

    /// Skips n bits.
    pub fn skip_bits(&mut self, n: u64) -> Result<()> {
        // Use checked arithmetic to prevent overflow on very large skip values
        let new_pos = self
            .position()
            .checked_add(n)
            .ok_or_else(|| BitvueError::Decode("Skip would cause position overflow".to_string()))?;

        let new_byte = (new_pos / 8) as usize;
        let new_bit = (new_pos % 8) as u8;

        if new_byte > self.data.len() || (new_byte == self.data.len() && new_bit > 0) {
            return Err(BitvueError::UnexpectedEof(self.position()));
        }

        self.byte_offset = new_byte;
        self.bit_offset = new_bit;
        Ok(())
    }

    /// Aligns to the next byte boundary.
    pub fn byte_align(&mut self) {
        if self.bit_offset != 0 {
            self.bit_offset = 0;
            self.byte_offset += 1;
        }
    }

    /// Returns true if currently byte-aligned.
    #[inline]
    pub fn is_byte_aligned(&self) -> bool {
        self.bit_offset == 0
    }

    /// Returns a slice of the remaining data (byte-aligned).
    ///
    /// Note: If not byte-aligned, this returns from the current byte position.
    pub fn remaining_data(&self) -> &'a [u8] {
        if self.byte_offset >= self.data.len() {
            &[]
        } else {
            &self.data[self.byte_offset..]
        }
    }

    /// Peeks at the next n bits without consuming them.
    pub fn peek_bits(&self, n: u8) -> Result<u32> {
        // Validate n is within valid range
        if n == 0 || n > 32 {
            return Err(BitvueError::Parse {
                offset: self.position(),
                message: format!("Cannot peek {} bits (must be 1-32)", n),
            });
        }

        // Check we have enough data
        if self.remaining_bits() < n as u64 {
            return Err(BitvueError::UnexpectedEof(self.position()));
        }

        let mut temp = Self {
            data: self.data,
            byte_offset: self.byte_offset,
            bit_offset: self.bit_offset,
        };
        temp.read_bits(n)
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // MSB-first BitReader tests

    #[test]
    fn test_read_bit() {
        let data = [0b10110100];
        let mut reader = BitReader::new(&data);

        assert!(reader.read_bit().unwrap());
        assert!(!reader.read_bit().unwrap());
        assert!(reader.read_bit().unwrap());
        assert!(reader.read_bit().unwrap());
        assert!(!reader.read_bit().unwrap());
        assert!(reader.read_bit().unwrap());
        assert!(!reader.read_bit().unwrap());
        assert!(!reader.read_bit().unwrap());
    }

    #[test]
    fn test_read_bits() {
        let data = [0b10110100, 0b11110000];
        let mut reader = BitReader::new(&data);

        assert_eq!(reader.read_bits(4).unwrap(), 0b1011);
        assert_eq!(reader.read_bits(4).unwrap(), 0b0100);
        assert_eq!(reader.read_bits(8).unwrap(), 0b11110000);
    }

    #[test]
    fn test_read_byte() {
        let data = [0xAB, 0xCD, 0xEF];
        let mut reader = BitReader::new(&data);

        assert_eq!(reader.read_byte().unwrap(), 0xAB);
        assert_eq!(reader.read_byte().unwrap(), 0xCD);
        assert_eq!(reader.read_byte().unwrap(), 0xEF);
    }

    #[test]
    fn test_position() {
        let data = [0xFF, 0xFF];
        let mut reader = BitReader::new(&data);

        assert_eq!(reader.position(), 0);
        reader.read_bits(3).unwrap();
        assert_eq!(reader.position(), 3);
        reader.read_bits(5).unwrap();
        assert_eq!(reader.position(), 8);
        reader.read_bits(4).unwrap();
        assert_eq!(reader.position(), 12);
    }

    #[test]
    fn test_skip_and_align() {
        let data = [0xFF, 0xFF, 0xFF];
        let mut reader = BitReader::new(&data);

        reader.read_bits(3).unwrap();
        assert_eq!(reader.position(), 3);

        reader.byte_align();
        assert_eq!(reader.position(), 8);

        reader.skip_bits(4).unwrap();
        assert_eq!(reader.position(), 12);
    }

    #[test]
    fn test_peek_bits() {
        let data = [0b10110100];
        let mut reader = BitReader::new(&data);

        assert_eq!(reader.peek_bits(4).unwrap(), 0b1011);
        assert_eq!(reader.position(), 0); // Position unchanged

        reader.read_bits(2).unwrap();
        assert_eq!(reader.peek_bits(4).unwrap(), 0b1101);
    }

    #[test]
    fn test_eof_error() {
        let data = [0xFF];
        let mut reader = BitReader::new(&data);

        reader.read_bits(8).unwrap();
        assert!(reader.read_bit().is_err());
    }

    // Exp-Golomb tests

    #[test]
    fn test_read_ue() {
        // ue(0) = 1 (single bit)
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

        // ue(3) = 00100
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

    // UVLC tests

    #[test]
    fn test_uvlc() {
        // uvlc(0) = 1
        // uvlc(1) = 010
        // uvlc(2) = 011
        // uvlc(3) = 00100
        let data = [0b10100110, 0b01000000];
        let mut reader = BitReader::new(&data);

        assert_eq!(reader.read_uvlc().unwrap(), 0); // 1
        assert_eq!(reader.read_uvlc().unwrap(), 1); // 010
        assert_eq!(reader.read_uvlc().unwrap(), 2); // 011
        assert_eq!(reader.read_uvlc().unwrap(), 3); // 00100
    }

    // Emulation prevention tests

    #[test]
    fn test_remove_emulation_prevention() {
        // Test basic removal: 0x00 0x00 0x03 -> 0x00 0x00
        let data = [0x00, 0x00, 0x03, 0x01, 0x00, 0x00, 0x03, 0x02];
        let result = remove_emulation_prevention_bytes(&data);
        assert_eq!(result, vec![0x00, 0x00, 0x01, 0x00, 0x00, 0x02]);
    }

    #[test]
    fn test_remove_emulation_prevention_no_match() {
        // No emulation prevention bytes
        let data = [0x00, 0x00, 0x01, 0x02, 0x03];
        let result = remove_emulation_prevention_bytes(&data);
        assert_eq!(result, vec![0x00, 0x00, 0x01, 0x02, 0x03]);
    }

    #[test]
    fn test_remove_emulation_prevention_edge_cases() {
        // Only 0x00 0x00 0x03 at the end
        let data = [0xFF, 0x00, 0x00, 0x03];
        let result = remove_emulation_prevention_bytes(&data);
        assert_eq!(result, vec![0xFF, 0x00, 0x00]);

        // Only 0x00 0x00 0x03 at the start
        let data = [0x00, 0x00, 0x03, 0xFF];
        let result = remove_emulation_prevention_bytes(&data);
        assert_eq!(result, vec![0x00, 0x00, 0xFF]);

        // Multiple consecutive emulation prevention bytes
        let data = [0x00, 0x00, 0x03, 0x00, 0x00, 0x03];
        let result = remove_emulation_prevention_bytes(&data);
        assert_eq!(result, vec![0x00, 0x00, 0x00, 0x00]);
    }

    // LSB-first BitReader tests

    #[test]
    fn test_lsb_read_bit() {
        let data = [0b10110100];
        let mut reader = LsbBitReader::new(&data);

        assert!(!reader.read_bit().unwrap()); // bit 0
        assert!(!reader.read_bit().unwrap()); // bit 1
        assert!(reader.read_bit().unwrap()); // bit 2
        assert!(!reader.read_bit().unwrap()); // bit 3
        assert!(reader.read_bit().unwrap()); // bit 4
        assert!(reader.read_bit().unwrap()); // bit 5
        assert!(!reader.read_bit().unwrap()); // bit 6
        assert!(reader.read_bit().unwrap()); // bit 7
    }

    #[test]
    fn test_lsb_read_bits() {
        let data = [0b10110100];
        let mut reader = LsbBitReader::new(&data);

        // Read 3 bits LSB-first: 0, 0, 1 = 0b100
        // bit 0 = 0, bit 1 = 0, bit 2 = 1
        assert_eq!(reader.read_bits(3).unwrap(), 0b100);

        // Read 3 more bits: 0, 1, 1 = 0b110
        assert_eq!(reader.read_bits(3).unwrap(), 0b110);
    }
}
