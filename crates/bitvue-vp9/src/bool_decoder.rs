//! VP9 Boolean Decoder
//!
//! Implements the VP9/VP8 range-arithmetic entropy decoder (Section 9.2 of
//! the VP9 bitstream specification). Used for decoding compressed header
//! probability updates and tile data in VP9 streams.

/// VP9 boolean arithmetic decoder.
///
/// The decoder maintains a range [0, 255] and a value window. Each call to
/// `read_bool` splits the range proportional to the given probability and
/// refills from the input data stream as needed.
pub struct Vp9BoolDecoder<'a> {
    data: &'a [u8],
    pos: usize,
    /// Current range: always in [128, 255] after renormalization.
    range: u32,
    /// Value window: a sliding 16-bit window into the bitstream.
    value: u32,
    /// Bits of `value` that are valid beyond the 8-bit range position.
    count: i32,
}

impl<'a> Vp9BoolDecoder<'a> {
    /// Initialize the bool decoder with the given data slice.
    ///
    /// Returns `None` if the data slice is too short to bootstrap the decoder.
    pub fn new(data: &'a [u8]) -> Option<Self> {
        if data.is_empty() {
            return None;
        }
        // Prime the decoder: read first two bytes into the value window.
        let b0 = data[0] as u32;
        let b1 = if data.len() > 1 { data[1] as u32 } else { 0 };
        let value = (b0 << 8) | b1;
        Some(Self {
            data,
            pos: 2,
            range: 255,
            value,
            count: 0,
        })
    }

    /// Refill the value window from the data stream.
    fn refill(&mut self) {
        let byte = if self.pos < self.data.len() {
            let b = self.data[self.pos] as u32;
            self.pos += 1;
            b
        } else {
            0
        };
        self.value = (self.value << 8) | byte;
        self.count += 8;
    }

    /// Decode one boolean symbol with the given probability.
    ///
    /// `prob` is the probability of the symbol being 0 (false), encoded as a
    /// value in [1, 255] where 128 ≈ 50% probability.
    ///
    /// Returns `true` for the LPS (less probable symbol, i.e. symbol = 1).
    pub fn read_bool(&mut self, prob: u8) -> bool {
        let split = 1 + (((self.range - 1) * prob as u32) >> 8);
        let big_split = split << self.count;
        let bit = if self.value >= big_split {
            self.range -= split;
            self.value -= big_split;
            true
        } else {
            self.range = split;
            false
        };
        // Renormalize: shift until range >= 128.
        // For u32 in [1, 255]: leading_zeros() - 24 gives the shift needed.
        if self.range > 0 {
            let shift = (self.range.leading_zeros() as i32) - 24;
            if shift > 0 {
                self.range <<= shift;
                self.value <<= shift;
                self.count -= shift;
            }
            while self.count < 0 {
                self.refill();
            }
        }
        bit
    }

    /// Decode an `n`-bit unsigned integer using fair (prob=128) coins.
    pub fn read_literal(&mut self, n: u8) -> u32 {
        (0..n).fold(0u32, |acc, _| (acc << 1) | (self.read_bool(128) as u32))
    }

    /// Returns the number of bytes consumed so far.
    pub fn bytes_consumed(&self) -> usize {
        // pos points past the last consumed byte; adjust for value buffer
        self.pos.saturating_sub(self.count.max(0) as usize / 8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_init_with_empty_data() {
        assert!(Vp9BoolDecoder::new(&[]).is_none());
    }

    #[test]
    fn test_init_with_one_byte() {
        assert!(Vp9BoolDecoder::new(&[0xFF]).is_some());
    }

    #[test]
    fn test_read_literal_all_ones() {
        // Data = [0xFF, 0xFF, ...] — all high bits should produce all-1 literals
        let data = [0xFF; 16];
        let mut dec = Vp9BoolDecoder::new(&data).unwrap();
        // prob=128 means 50/50; with value = 0xFFFF, it should read LPS (1) initially
        let _ = dec.read_literal(8); // just check it doesn't panic
    }
}
