//! LSB-first reader (VP9 uncompressed header).

use crate::{BitvueError, Result};

/// Bit-level reader for LSB-first (little-endian bit order) parsing.
///
/// Used by VP9 for the uncompressed header. VP9's compressed header uses
/// arithmetic coding and doesn't use bit-by-bit reading.
///
/// # Bit Reading Order
///
/// Bits are read LSB-first within each byte. For a byte `0b10110100`:
/// - Bit 0: 0 (LSB, position 0)
/// - Bit 1: 0 (position 1)
/// - Bit 2: 1 (position 2)
/// - Bit 3: 0 (position 3)
/// - Bit 4: 1 (position 4)
/// - Bit 5: 1 (position 5)
/// - Bit 6: 0 (position 6)
/// - Bit 7: 1 (MSB, position 7)
#[derive(Debug, Clone, Copy)]
pub struct LsbBitReader<'a> {
    /// Source data slice
    data: &'a [u8],
    /// Current byte offset
    byte_offset: usize,
    /// Current bit offset within the byte (0-7, LSB first)
    bit_offset: u8,
}

impl<'a> LsbBitReader<'a> {
    /// Creates a new LSB-first BitReader from a byte slice.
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

    /// Returns the number of remaining bits.
    #[inline]
    pub fn remaining_bits(&self) -> u64 {
        let total_bits = (self.data.len() as u64) * 8;
        total_bits.saturating_sub(self.position())
    }

    /// Returns true if there's more data to read.
    #[inline]
    pub fn has_more(&self) -> bool {
        self.byte_offset < self.data.len()
    }

    /// Reads a single bit (LSB-first).
    pub fn read_bit(&mut self) -> Result<bool> {
        if self.byte_offset >= self.data.len() {
            return Err(BitvueError::UnexpectedEof(self.position()));
        }

        let byte = self.data[self.byte_offset];
        let bit = (byte >> self.bit_offset) & 1;

        self.bit_offset += 1;
        if self.bit_offset == 8 {
            self.bit_offset = 0;
            self.byte_offset += 1;
        }

        Ok(bit == 1)
    }

    /// Reads up to 32 bits (LSB-first).
    pub fn read_bits(&mut self, n: u8) -> Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        if n > 32 {
            return Err(BitvueError::Parse {
                offset: self.position(),
                message: format!("Cannot read more than 32 bits at once, requested {}", n),
            });
        }

        // Fail before consuming anything, like the MSB reader.
        if self.remaining_bits() < u64::from(n) {
            return Err(BitvueError::UnexpectedEof(self.position()));
        }

        let mut result: u32 = 0;
        for i in 0..n {
            if self.read_bit()? {
                result |= 1 << i;
            }
        }
        Ok(result)
    }

    /// Skips n bits.
    pub fn skip_bits(&mut self, n: u64) -> Result<()> {
        // Use checked arithmetic to prevent overflow on very large skip values
        let new_pos = self
            .position()
            .checked_add(n)
            .ok_or_else(|| BitvueError::Decode("Skip would cause position overflow".to_string()))?;

        let total_bits = (self.data.len() as u64) * 8;
        if new_pos > total_bits {
            return Err(BitvueError::UnexpectedEof(self.position()));
        }
        self.byte_offset = (new_pos / 8) as usize;
        self.bit_offset = (new_pos % 8) as u8;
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
}
