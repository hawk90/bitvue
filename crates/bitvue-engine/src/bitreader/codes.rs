//! Variable-length codes read through [`BitReader`]: Exp-Golomb (ue/se), AV1 uvlc() and LEB128.

use crate::{BitvueError, Result};

use super::BitReader;

/// Exp-Golomb coding extension for BitReader.
///
/// Used by H.264/AVC, HEVC/H.265, and VVC/H.266 for variable-length coding.
pub trait ExpGolombReader {
    /// Reads an unsigned Exp-Golomb coded value (ue(v)).
    ///
    /// Format: `[M zeros][1][INFO]`
    /// Value = 2^M + INFO - 1
    ///
    /// # Examples
    /// - ue(0) = 1 (binary: 1)
    /// - ue(1) = 010 (binary: 010)
    /// - ue(2) = 011 (binary: 011)
    /// - ue(3) = 00100 (binary: 00100)
    fn read_ue(&mut self) -> Result<u32>;

    /// Reads a signed Exp-Golomb coded value (se(v)).
    ///
    /// Derived from ue(v): se = (-1)^(k+1) * ceil(k/2)
    fn read_se(&mut self) -> Result<i32>;
}

/// Largest number of leading zeros of an ue(v) / uvlc() code whose value fits a u32 (2^32 - 2).
const MAX_PREFIX_ZEROS: u32 = 31;

/// The value of a code with `leading_zeros` zeros and `suffix` as the bits after the stop bit.
#[inline]
fn prefix_code_value(leading_zeros: u32, suffix: u32) -> u32 {
    (1 << leading_zeros) - 1 + suffix
}

impl BitReader<'_> {
    /// Reads `[M zeros][1][M bits]` bit by bit, the shared form of ue(v) and AV1's uvlc().
    /// More than [`MAX_PREFIX_ZEROS`] zeros is a parse error named after `code`, reported after
    /// the 32nd zero without reading further.
    fn read_prefix_code(&mut self, code: &str) -> Result<u32> {
        let mut leading_zeros = 0u32;
        // Bounded loop: stops at the stop bit or one zero past the maximum.
        while leading_zeros <= MAX_PREFIX_ZEROS {
            if self.read_bit()? {
                break;
            }
            leading_zeros += 1;
        }
        if leading_zeros > MAX_PREFIX_ZEROS {
            return Err(BitvueError::Parse {
                offset: self.position(),
                message: format!("{} exceeded maximum zeros ({})", code, MAX_PREFIX_ZEROS),
            });
        }
        if leading_zeros == 0 {
            return Ok(0);
        }
        let suffix = self.read_bits(leading_zeros as u8)?;
        Ok(prefix_code_value(leading_zeros, suffix))
    }
}

impl ExpGolombReader for BitReader<'_> {
    fn read_ue(&mut self) -> Result<u32> {
        // Per H.264 spec, maximum leading zeros is 31 (for value 2^32-2).
        // With fewer than 32 bits left a code cannot have 32 zeros, so only the fast path can
        // see too many; the bit-by-bit path below ends in EOF first.
        if self.remaining_bits() < 32 {
            return self.read_prefix_code("Exp-Golomb");
        }

        // Fast path: leading_zeros() of the next 32 bits.
        let bits = self.peek_bits(32)?;
        let leading_zeros = bits.leading_zeros();

        // Check BEFORE any processing to prevent bypass
        if leading_zeros > MAX_PREFIX_ZEROS {
            return Err(BitvueError::Parse {
                offset: self.position(),
                message: format!(
                    "Exp-Golomb leading zeros exceeded maximum ({})",
                    MAX_PREFIX_ZEROS
                ),
            });
        }

        // Skip the leading zeros and the stop bit
        self.skip_bits(leading_zeros as u64 + 1)?;
        if leading_zeros == 0 {
            return Ok(0);
        }
        let suffix = self.read_bits(leading_zeros as u8)?;
        Ok(prefix_code_value(leading_zeros, suffix))
    }

    fn read_se(&mut self) -> Result<i32> {
        let ue = self.read_ue()?;
        let sign = if ue & 1 == 0 { -1 } else { 1 };
        Ok(sign * ue.div_ceil(2) as i32)
    }
}

/// UVLC (Unsigned Variable Length Code) extension for BitReader.
///
/// Used by AV1 for variable-length coding.
pub trait UvlcReader {
    /// Reads an unsigned variable length code (uvlc).
    ///
    /// AV1 spec: uvlc() reads leadingZeros, then value
    fn read_uvlc(&mut self) -> Result<u32>;
}

impl UvlcReader for BitReader<'_> {
    fn read_uvlc(&mut self) -> Result<u32> {
        // AV1 spec: maximum leading zeros is 31 (same as Exp-Golomb)
        self.read_prefix_code("UVLC")
    }
}

/// LEB128 (Little Endian Base 128) extension for BitReader.
///
/// No caller in the workspace (it was written for the removed AV3 crate). AV1 OBU sizes are read
/// by `bitvue_av1_codec::leb128` instead, which stops at AV1's 8 bytes; this reader accepts 9
/// (#1044).
pub trait Leb128Reader {
    /// Reads an unsigned LEB128 encoded integer.
    fn read_leb128(&mut self) -> Result<u64>;

    /// Reads a signed LEB128 encoded integer.
    fn read_leb128_i64(&mut self) -> Result<i64>;
}

impl BitReader<'_> {
    /// Reads the 7-bit groups of a LEB128 value (from any bit position, 8 bits per byte).
    /// Returns the groups as a u64 and the number of payload bits (7 per byte).
    ///
    /// The limit is a shift of 56: a ninth continuation byte is a parse error, so the longest
    /// encoding is 9 bytes and 63 bits, which always fit a u64 and an i64. (The decoder once also
    /// declared a 10-byte limit, which this shift check made unreachable; see #1044.)
    fn read_leb128_groups(&mut self) -> Result<(u64, u32)> {
        const MAX_LEB128_SHIFT: u32 = 56;

        let mut value: u64 = 0;
        let mut shift = 0;
        loop {
            let byte = self.read_bits(8)?;
            value |= u64::from(byte & 0x7F) << shift;
            if (byte & 0x80) == 0 {
                return Ok((value, shift + 7));
            }
            shift += 7;
            // Checked after the shift so that exactly MAX_LEB128_SHIFT is still allowed
            if shift > MAX_LEB128_SHIFT {
                return Err(BitvueError::Parse {
                    offset: self.position(),
                    message: format!("LEB128 exceeded {} bits", MAX_LEB128_SHIFT),
                });
            }
        }
    }
}

impl Leb128Reader for BitReader<'_> {
    fn read_leb128(&mut self) -> Result<u64> {
        self.read_leb128_groups().map(|(value, _)| value)
    }

    fn read_leb128_i64(&mut self) -> Result<i64> {
        let (value, bits) = self.read_leb128_groups()?;
        // At most 63 payload bits: the cast keeps the value and bit 63 is still clear.
        let mut value = value as i64;
        // Sign extend from the top payload bit (bit 6 of the last byte); `bits` <= 63.
        if (value >> (bits - 1)) & 1 != 0 {
            value |= -1i64 << bits;
        }
        Ok(value)
    }
}
