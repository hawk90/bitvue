//! CABAC slice-data walk (7.3.4, 9.3) as far as it can go without decoding a coded macroblock:
//! mb_skip_flag and end_of_slice_flag of the skipped macroblocks of a P, SP or B slice.
//!
//! At the first macroblock with mb_skip_flag 0 the walk stops: reading on needs the mb_type,
//! mb_pred, coded_block_pattern, mb_qp_delta and residual binarizations and their context
//! selection, which are not implemented. The walk it replaces decoded mb_skip_flag with context
//! init values that are not Table 9-13 / 9-14, skipped end_of_slice_flag, and read the
//! macroblock types with a wrong binarization (#1022), so everything after the first bin was
//! noise reported as macroblocks. I slices are not walked at all (they have no mb_skip_flag).

/// LPS range table (H.264 spec Table 9-44). Rows 41 and 42 used to read [17, 21, 24, 28] and
/// [16, 20, 23, 26]: with them, 6 of 105 CABAC P/B slices of the clips in test_data decoded a
/// different mb_skip_flag run than FFmpeg's `-debug mb_type`, with these values none does.
/// Indexed by [pStateIdx][qCodIRangeIdx], where qCodIRangeIdx = (codIRange >> 6) & 3.
#[rustfmt::skip]
pub(super) static RANGE_LPS: [[u8; 4]; 64] = [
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

/// MPS state transitions (H.264 spec Table 9-45).
#[rustfmt::skip]
pub(super) static TRANS_MPS: [u8; 64] = [
     1, 2, 3, 4, 5, 6, 7, 8, 9,10,11,12,13,14,15,16,
    17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,
    33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,
    49,50,51,52,53,54,55,56,57,58,59,60,61,62,62,63,
];

/// LPS state transitions (H.264 spec Table 9-45).
#[rustfmt::skip]
pub(super) static TRANS_LPS: [u8; 64] = [
     0, 0, 1, 2, 2, 4, 4, 5, 6, 7, 8, 9, 9,11,11,12,
    13,13,15,15,16,16,18,18,19,19,21,21,22,22,23,24,
    24,25,26,26,27,27,28,29,29,30,30,31,32,32,33,33,
    34,34,35,35,36,36,37,37,38,38,39,39,40,40,41,41,
];

/// (m, n) of mb_skip_flag ctxIdx 11 (P, SP slices) by cabac_init_idc (Table 9-13). ctxIdx 12 and
/// 13 (ctxIdxInc 1, 2) are never used by the walk: see [`walk_cabac_skip_run`].
const P_SKIP_INIT: [(i32, i32); 3] = [(23, 33), (22, 25), (29, 16)];

/// (m, n) of mb_skip_flag ctxIdx 24 (B slices) by cabac_init_idc (Table 9-14).
const B_SKIP_INIT: [(i32, i32); 3] = [(18, 64), (26, 34), (20, 40)];

/// (pStateIdx, valMPS) of a context variable with `(m, n)` at SliceQPY `qp` (9.3.1.1, 9-5).
pub(super) fn cabac_init_ctx((m, n): (i32, i32), qp: i32) -> (u8, u8) {
    let pre = (((m * qp.clamp(0, 51)) >> 4) + n).clamp(1, 126);
    if pre <= 63 {
        ((63 - pre) as u8, 0)
    } else {
        ((pre - 64) as u8, 1)
    }
}

/// The arithmetic decoding engine (9.3.1.2, 9.3.3.2) over the RBSP of a slice NAL unit.
pub(super) struct CabacDecoder<'a> {
    data: &'a [u8],
    /// Next bit of `data` to read.
    bit: usize,
    cod_i_range: u32,
    cod_i_offset: u32,
}

impl<'a> CabacDecoder<'a> {
    /// Initialization at byte `start` of `data` (9.3.1.2): codIRange 510, codIOffset
    /// read_bits(9), which must not be 510 or 511. `None` when the data is too short or the
    /// offset is out of range.
    pub(super) fn new(data: &'a [u8], start: usize) -> Option<Self> {
        let mut d = CabacDecoder {
            data,
            bit: start.checked_mul(8)?,
            cod_i_range: 510,
            cod_i_offset: 0,
        };
        for _ in 0..9 {
            d.cod_i_offset = (d.cod_i_offset << 1) | d.read_bit()?;
        }
        (d.cod_i_offset < 510).then_some(d)
    }

    /// One bit of the RBSP; `None` past its end (a conformant slice never reads past its
    /// rbsp_stop_one_bit, see [`Self::ends_at_stop_bit`]).
    fn read_bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.bit / 8)?;
        let b = u32::from(byte >> (7 - self.bit % 8)) & 1;
        self.bit += 1;
        Some(b)
    }

    fn renorm(&mut self) -> Option<()> {
        while self.cod_i_range < 256 {
            self.cod_i_range <<= 1;
            self.cod_i_offset = (self.cod_i_offset << 1) | self.read_bit()?;
        }
        Some(())
    }

    /// DecodeDecision (9.3.3.2.1) with the context variable `ctx` (pStateIdx, valMPS). `None`
    /// when the data runs out.
    pub(super) fn decode_bin(&mut self, ctx: &mut (u8, u8)) -> Option<u8> {
        let (state, mps) = ctx;
        let q = ((self.cod_i_range >> 6) & 3) as usize;
        let range_lps = u32::from(RANGE_LPS[*state as usize][q]);
        self.cod_i_range -= range_lps;
        let bin = if self.cod_i_offset >= self.cod_i_range {
            self.cod_i_offset -= self.cod_i_range;
            self.cod_i_range = range_lps;
            let bin = 1 - *mps;
            if *state == 0 {
                *mps = 1 - *mps;
            }
            *state = TRANS_LPS[*state as usize];
            bin
        } else {
            *state = TRANS_MPS[*state as usize];
            *mps
        };
        self.renorm()?;
        Some(bin)
    }

    /// DecodeTerminate (9.3.3.2.2.3). `None` when the data runs out.
    pub(super) fn decode_terminate(&mut self) -> Option<bool> {
        self.cod_i_range -= 2;
        if self.cod_i_offset >= self.cod_i_range {
            Some(true)
        } else {
            self.renorm()?;
            Some(false)
        }
    }

    /// After end_of_slice_flag 1: the last bit the engine read is the rbsp_stop_one_bit of
    /// rbsp_slice_trailing_bits() (the encoder's flush, 9.3.4.5, writes the stop bit as the last
    /// of the bits the decoder has read at that point), and every byte after the one holding it
    /// is 0 (cabac_zero_words, trailing zero bytes).
    ///
    /// The rest of the stop bit's byte (rbsp_alignment_zero_bits) is not checked: x264's flush
    /// sets one of those bits from a per-frame pattern (`0x35a4e4f5 >> (i_frame & 31) & 1`), so
    /// about half of the x264 slices in test_data have a 1 after the stop bit. Requiring zero
    /// there would call every such slice desynchronised.
    pub(super) fn ends_at_stop_bit(&self) -> bool {
        let Some(last) = self.bit.checked_sub(1) else {
            return false;
        };
        let stop_bit = self.data.get(last / 8).map(|b| (b >> (7 - last % 8)) & 1);
        stop_bit == Some(1) && self.data[last / 8 + 1..].iter().all(|&b| b == 0)
    }
}

/// The skipped macroblocks a CABAC P, SP or B slice starts with: `skipped` is called with each
/// one's address, in decoding order, from `first_mb`. Returns true when the slice ends after
/// them (end_of_slice_flag 1, then rbsp_slice_trailing_bits()): every macroblock of the slice was
/// skipped and read. False when it stops at a coded macroblock, at a bin it cannot decode, or at
/// the end of the picture without end_of_slice_flag.
///
/// `data` is the slice NAL unit's RBSP and `start` the byte after the slice header's
/// cabac_alignment_one_bits.
pub(super) fn walk_cabac_skip_run(
    data: &[u8],
    start: usize,
    first_mb: u32,
    total_mbs: u32,
    is_b: bool,
    cabac_init_idc: u32,
    slice_qp: i32,
    mut skipped: impl FnMut(u32),
) -> bool {
    let table = if is_b { &B_SKIP_INIT } else { &P_SKIP_INIT };
    let Some(&init) = table.get(cabac_init_idc as usize) else {
        return false;
    };
    let mut ctx = cabac_init_ctx(init, slice_qp);
    let Some(mut cabac) = CabacDecoder::new(data, start) else {
        return false;
    };
    // Every macroblock before the current one in the slice was skipped, so condTermFlagN
    // (9.3.3.1.1.1) is 0 for every available neighbour as well as for unavailable ones: the
    // ctxIdxInc of mb_skip_flag is always 0 here.
    let mut mb_addr = first_mb;
    while mb_addr < total_mbs {
        match cabac.decode_bin(&mut ctx) {
            Some(1) => {}
            _ => return false,
        }
        skipped(mb_addr);
        mb_addr += 1;
        match cabac.decode_terminate() {
            Some(true) => return cabac.ends_at_stop_bit(),
            Some(false) => {}
            None => return false,
        }
    }
    false
}
