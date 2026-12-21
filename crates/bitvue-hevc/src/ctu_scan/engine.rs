//! The arithmetic decoding engine (H.265 9.3.2.5, 9.3.4.3) over the RBSP bytes of a slice
//! segment, and its tables (Tables 9-52, 9-53).

use super::contexts::{self, Contexts};
use super::ScanError;

/// rangeTabLps (Table 9-52, the same as H.264 Table 9-44). Rows 41 and 42 used to read
/// [17, 21, 24, 28] and [16, 20, 23, 26]; with them 7 slice segments of hevc_test and
/// sample_hevc ran into a desync (end_of_slice_segment_flag 0 at the last CTB) that the right
/// values remove (#1130).
#[rustfmt::skip]
pub(super) static RANGE_TAB_LPS: [[u8; 4]; 64] = [
    [128,176,208,240],[128,167,197,227],[128,158,187,216],[123,150,178,205],
    [116,142,169,195],[111,135,160,185],[105,128,152,175],[100,122,144,166],
    [ 95,116,137,158],[ 90,110,130,150],[ 85,104,123,142],[ 81, 99,117,135],
    [ 77, 94,111,128],[ 73, 89,105,122],[ 69, 85,100,116],[ 66, 80, 95,110],
    [ 62, 76, 90,104],[ 59, 72, 86, 99],[ 56, 69, 81, 94],[ 53, 65, 77, 89],
    [ 51, 62, 73, 85],[ 48, 59, 69, 80],[ 46, 56, 66, 76],[ 43, 53, 63, 72],
    [ 41, 50, 59, 69],[ 39, 48, 56, 65],[ 37, 45, 54, 62],[ 35, 43, 51, 59],
    [ 33, 41, 48, 56],[ 32, 39, 46, 53],[ 30, 37, 43, 50],[ 29, 35, 41, 48],
    [ 27, 33, 39, 45],[ 26, 31, 37, 43],[ 24, 30, 35, 41],[ 23, 28, 33, 39],
    [ 22, 27, 32, 37],[ 21, 26, 30, 35],[ 20, 24, 29, 33],[ 19, 23, 27, 31],
    [ 18, 22, 26, 30],[ 17, 21, 25, 28],[ 16, 20, 23, 27],[ 15, 19, 22, 25],
    [ 14, 18, 21, 24],[ 14, 17, 20, 23],[ 13, 16, 19, 22],[ 12, 15, 18, 21],
    [ 12, 14, 17, 20],[ 11, 14, 16, 19],[ 11, 13, 15, 18],[ 10, 12, 15, 17],
    [ 10, 12, 14, 16],[  9, 11, 13, 15],[  9, 11, 12, 14],[  8, 10, 12, 14],
    [  8,  9, 11, 13],[  7,  9, 11, 12],[  7,  9, 10, 12],[  7,  8, 10, 11],
    [  6,  8,  9, 11],[  6,  7,  9, 10],[  6,  7,  8,  9],[  2,  2,  2,  2],
];

/// transIdxMps / transIdxLps (Table 9-53).
#[rustfmt::skip]
pub(super) static TRANS_IDX_MPS: [u8; 64] = [
     1, 2, 3, 4, 5, 6, 7, 8, 9,10,11,12,13,14,15,16,
    17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,
    33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,
    49,50,51,52,53,54,55,56,57,58,59,60,61,62,62,63,
];
#[rustfmt::skip]
pub(super) static TRANS_IDX_LPS: [u8; 64] = [
     0, 0, 1, 2, 2, 4, 4, 5, 6, 7, 8, 9, 9,11,11,12,
    13,13,15,15,16,16,18,18,19,19,21,21,22,22,23,24,
    24,25,26,26,27,27,28,29,29,30,30,30,31,32,32,33,
    33,33,34,34,35,35,35,36,36,36,37,37,37,38,38,63,
];

/// Reads past the end that the engine tolerates: the 9-bit look-ahead of the last bins of a slice
/// may reach into missing cabac_zero_words, never further.
pub(super) const OVERRUN_BITS: usize = 16;

/// The arithmetic decoding engine over RBSP bytes.
pub(super) struct Engine<'a> {
    pub(super) data: &'a [u8],
    /// Next bit to read.
    pub(super) bit: usize,
    pub(super) range: u32,
    pub(super) offset: u32,
    /// Byte where the current substream starts (for the bit positions of the trace).
    pub(super) substream_start: usize,
}

impl<'a> Engine<'a> {
    /// Initialization at byte `start` (9.3.2.5): ivlCurrRange 510, ivlOffset read_bits(9), which
    /// must not be 510 or 511.
    pub(super) fn new(data: &'a [u8], start: usize) -> Result<Self, ScanError> {
        let mut e = Engine {
            data,
            bit: start * 8,
            range: 510,
            offset: 0,
            substream_start: start,
        };
        e.restart(start)?;
        Ok(e)
    }

    /// Initialization at byte `start` of the same substream (after pcm_sample(), 9.3.2.5).
    pub(super) fn restart(&mut self, start: usize) -> Result<(), ScanError> {
        if start >= self.data.len() {
            return Err(ScanError::Desync(format!(
                "arithmetic decoder starts at byte {start}, past the {} bytes of the NAL unit",
                self.data.len()
            )));
        }
        self.bit = start * 8;
        self.range = 510;
        self.offset = 0;
        for _ in 0..9 {
            self.offset = (self.offset << 1) | self.read_bit()?;
        }
        if self.offset >= 510 {
            return Err(ScanError::Desync(format!(
                "ivlOffset {} at initialization",
                self.offset
            )));
        }
        Ok(())
    }

    pub(super) fn read_bit(&mut self) -> Result<u32, ScanError> {
        let byte = self.bit / 8;
        let b = match self.data.get(byte) {
            Some(&v) => u32::from(v >> (7 - self.bit % 8)) & 1,
            None if self.bit < self.data.len() * 8 + OVERRUN_BITS => 0,
            None => return Err(ScanError::Desync("slice data ran out".to_string())),
        };
        self.bit += 1;
        Ok(b)
    }

    fn renorm(&mut self) -> Result<(), ScanError> {
        while self.range < 256 {
            self.range <<= 1;
            self.offset = (self.offset << 1) | self.read_bit()?;
        }
        Ok(())
    }

    /// DecodeDecision (9.3.4.3.2) with context variable `idx` of `ctx`.
    pub(super) fn decision(&mut self, ctx: &mut Contexts, idx: usize) -> Result<bool, ScanError> {
        contexts::record(idx, ctx.init_type);
        let (state, mps) = &mut ctx.s[idx];
        let lps = u32::from(RANGE_TAB_LPS[*state as usize][((self.range >> 6) & 3) as usize]);
        self.range -= lps;
        let bin = if self.offset >= self.range {
            self.offset -= self.range;
            self.range = lps;
            let bin = 1 - *mps;
            if *state == 0 {
                *mps = 1 - *mps;
            }
            *state = TRANS_IDX_LPS[*state as usize];
            bin
        } else {
            *state = TRANS_IDX_MPS[*state as usize];
            *mps
        };
        self.renorm()?;
        if self.offset >= self.range {
            return Err(ScanError::Desync(format!(
                "ivlOffset {} not below ivlCurrRange {}",
                self.offset, self.range
            )));
        }
        Ok(bin == 1)
    }

    /// DecodeBypass (9.3.4.3.4).
    pub(super) fn bypass(&mut self) -> Result<bool, ScanError> {
        self.offset = (self.offset << 1) | self.read_bit()?;
        if self.offset >= self.range {
            self.offset -= self.range;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// `n` bypass bins, first bin most significant (fixed-length binarization).
    pub(super) fn bypass_bits(&mut self, n: u32) -> Result<u32, ScanError> {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | u32::from(self.bypass()?);
        }
        Ok(v)
    }

    /// The alignment before bypass bins with cabac_bypass_alignment_enabled_flag (9.3.4.3.6):
    /// ivlCurrRange 256.
    pub(super) fn align(&mut self) {
        self.range = 256;
    }

    /// DecodeTerminate (9.3.4.3.5).
    pub(super) fn terminate(&mut self) -> Result<bool, ScanError> {
        self.range -= 2;
        if self.offset >= self.range {
            Ok(true)
        } else {
            self.renorm()?;
            Ok(false)
        }
    }

    /// After a terminating bin equal to 1 (9.3.4.3.5): the last bit the engine read into
    /// ivlOffset is the rbsp_stop_one_bit / alignment_bit_equal_to_one (or, after pcm_flag, the
    /// last bit before the pcm_alignment_zero_bits), and zero bits follow to the byte boundary.
    /// Returns the byte after them.
    pub(super) fn finish(&mut self) -> Result<usize, ScanError> {
        let last = self.bit - 1;
        if self.last_bit() != 1 {
            return Err(ScanError::Desync(format!(
                "stop / alignment bit at {last} is 0"
            )));
        }
        while !self.bit.is_multiple_of(8) {
            if self.read_bit()? != 0 {
                return Err(ScanError::Desync(format!(
                    "alignment zero bit at {} is 1",
                    self.bit - 1
                )));
            }
        }
        Ok(self.bit / 8)
    }

    /// The last bit the engine read.
    pub(super) fn last_bit(&self) -> u8 {
        let last = self.bit.saturating_sub(1);
        self.data
            .get(last / 8)
            .map_or(0, |b| (b >> (7 - last % 8)) & 1)
    }

    /// The state the trace prints: `@<bit in the substream>,<ivlCurrRange>,<ivlOffset>`.
    pub(super) fn state(&self) -> String {
        format!(
            "@{},{},{}",
            self.bit - self.substream_start * 8,
            self.range,
            self.offset
        )
    }
}
