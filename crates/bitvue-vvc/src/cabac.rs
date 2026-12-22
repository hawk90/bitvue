//! CABAC of H.266 (9.3): context variables with the two-rate probability model (9.3.2.2,
//! 9.3.4.3.2.2) and the arithmetic decoding engine (9.3.4.3) over one substream of
//! `slice_data()`.

/// One context variable: the two probability estimates `pStateIdx0` (10 bits) and
/// `pStateIdx1` (14 bits) with their adaptation rates `shift0`/`shift1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Context {
    pub(crate) p0: u16,
    pub(crate) p1: u16,
    pub(crate) shift0: u8,
    pub(crate) shift1: u8,
}

impl Context {
    /// Initialization of a context variable (9.3.2.2, equations 1519-1524) from its
    /// `initValue`, `shiftIdx` and `SliceQpY`.
    pub(crate) fn new(init_value: u8, shift_idx: u8, slice_qp_y: i32) -> Self {
        let slope_idx = i32::from(init_value >> 3);
        let offset_idx = i32::from(init_value & 7);
        let m = slope_idx - 4;
        let n = offset_idx * 18 + 1;
        let qp = slice_qp_y.clamp(0, 63);
        let pre_ctx_state = (((m * (qp - 16)) >> 1) + n).clamp(1, 127);
        let shift0 = (shift_idx >> 2) + 2;
        Self {
            p0: (pre_ctx_state << 3) as u16,
            p1: (pre_ctx_state << 7) as u16,
            shift0,
            shift1: (shift_idx & 3) + 3 + shift0,
        }
    }

    /// `pState` of 9.3.4.3.2.1 (15 bits).
    fn p_state(&self) -> u32 {
        u32::from(self.p1) + 16 * u32::from(self.p0)
    }

    /// `valMps` of 9.3.4.3.2.1.
    pub(crate) fn val_mps(&self) -> u32 {
        self.p_state() >> 14
    }

    /// `ivlLpsRange` for the current `ivlCurrRange` (9.3.4.3.2.1).
    fn lps_range(&self, range: u32) -> u32 {
        let q_range_idx = range >> 5;
        let p = self.p_state();
        let p = if self.val_mps() == 1 { 32767 - p } else { p };
        ((q_range_idx * (p >> 9)) >> 1) + 4
    }

    /// State transition after a bin (9.3.4.3.2.2).
    fn update(&mut self, bin: u32) {
        let s0 = self.shift0;
        let s1 = self.shift1;
        self.p0 = self.p0 - (self.p0 >> s0) + ((1023 * bin as u16) >> s0);
        self.p1 = self.p1 - (self.p1 >> s1) + ((16383 * bin as u16) >> s1);
    }
}

/// The arithmetic decoding engine (9.3.4.3) reading one substream bit by bit. Every read past
/// the end of the data returns `None`: the parse of the substream stops there.
#[derive(Debug, Clone)]
pub(crate) struct ArithDecoder<'a> {
    data: &'a [u8],
    /// Bits read so far from `data`.
    bits: usize,
    range: u32,
    offset: u32,
}

impl<'a> ArithDecoder<'a> {
    /// Initialization of the arithmetic decoding engine (9.3.2.5): `ivlCurrRange` = 510 and
    /// `ivlOffset` = `read_bits(9)`. `None` when fewer than 9 bits remain or when `ivlOffset`
    /// is 510 or 511, which a conforming substream never has.
    pub(crate) fn new(data: &'a [u8]) -> Option<Self> {
        let mut d = Self {
            data,
            bits: 0,
            range: 510,
            offset: 0,
        };
        for _ in 0..9 {
            d.offset = (d.offset << 1) | d.read_bit()?;
        }
        (d.offset < 510).then_some(d)
    }

    fn read_bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.bits / 8)?;
        let bit = (byte >> (7 - self.bits % 8)) & 1;
        self.bits += 1;
        Some(u32::from(bit))
    }

    /// RenormD (9.3.4.3.3).
    fn renorm(&mut self) -> Option<()> {
        while self.range < 256 {
            self.range <<= 1;
            self.offset = (self.offset << 1) | self.read_bit()?;
        }
        Some(())
    }

    /// DecodeDecision (9.3.4.3.2) with context `ctx`, which is updated.
    pub(crate) fn decision(&mut self, ctx: &mut Context) -> Option<u32> {
        let lps = ctx.lps_range(self.range);
        let mps = ctx.val_mps();
        self.range -= lps;
        let bin = if self.offset >= self.range {
            self.offset -= self.range;
            self.range = lps;
            1 - mps
        } else {
            mps
        };
        ctx.update(bin);
        self.renorm()?;
        Some(bin)
    }

    /// Bits read, `ivlCurrRange` and `ivlOffset`.
    pub(crate) fn state(&self) -> (usize, u32, u32) {
        (self.bits, self.range, self.offset)
    }

    /// DecodeBypass (9.3.4.3.4).
    pub(crate) fn bypass(&mut self) -> Option<u32> {
        self.offset = (self.offset << 1) | self.read_bit()?;
        if self.offset >= self.range {
            self.offset -= self.range;
            Some(1)
        } else {
            Some(0)
        }
    }

    /// `n` bypass bins as an unsigned value, first bin most significant (FL binarization,
    /// 9.3.3.7, of bypass-coded elements).
    pub(crate) fn bypass_bits(&mut self, n: u32) -> Option<u32> {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | self.bypass()?;
        }
        Some(v)
    }

    /// DecodeTerminate (9.3.4.3.5). After a 1 the substream ends: the encoder's flush wrote
    /// the bits up to [`Self::end_bits`], the last of them the `alignment_bit_equal_to_one`
    /// of `byte_alignment()`.
    pub(crate) fn terminate(&mut self) -> Option<u32> {
        self.range -= 2;
        if self.offset >= self.range {
            Some(1)
        } else {
            self.renorm()?;
            Some(0)
        }
    }

    /// After a terminate bin equal to 1: the bit position after the bits the encoder flushed
    /// (9.3.5.6 EncodeFlush), whose last bit, the `alignment_bit_equal_to_one` of
    /// `byte_alignment()`, the decoder has already read. The zero bits up to the byte boundary
    /// follow.
    pub(crate) fn end_bits(&self) -> usize {
        self.bits
    }
}

#[cfg(test)]
pub(crate) mod encoder {
    //! The arithmetic encoder of 9.3.5 (EncodeDecision, EncodeBypass, EncodeTerminate,
    //! EncodeFlush), used to round-trip bins through [`super::ArithDecoder`].
    use super::Context;

    #[derive(Debug, Default)]
    pub(crate) struct ArithEncoder {
        low: u32,
        range: u32,
        first_bit: bool,
        outstanding: u32,
        pub(crate) bits: Vec<u8>,
    }

    impl ArithEncoder {
        /// InitEncoder (9.3.5.2? of HEVC/VVC): ivlLow 0, ivlCurrRange 510, firstBitFlag 1.
        pub(crate) fn new() -> Self {
            Self {
                low: 0,
                range: 510,
                first_bit: true,
                outstanding: 0,
                bits: Vec::new(),
            }
        }

        fn put_bit(&mut self, b: u8) {
            if self.first_bit {
                self.first_bit = false;
            } else {
                self.bits.push(b);
            }
            while self.outstanding > 0 {
                self.bits.push(1 - b);
                self.outstanding -= 1;
            }
        }

        fn renorm(&mut self) {
            while self.range < 256 {
                if self.low < 256 {
                    self.put_bit(0);
                } else if self.low >= 512 {
                    self.low -= 512;
                    self.put_bit(1);
                } else {
                    self.low -= 256;
                    self.outstanding += 1;
                }
                self.range <<= 1;
                self.low <<= 1;
            }
        }

        pub(crate) fn decision(&mut self, ctx: &mut Context, bin: u32) {
            let lps = ctx.lps_range(self.range);
            self.range -= lps;
            if bin != ctx.val_mps() {
                self.low += self.range;
                self.range = lps;
            }
            ctx.update(bin);
            self.renorm();
        }

        pub(crate) fn bypass(&mut self, bin: u32) {
            self.low <<= 1;
            if bin == 1 {
                self.low += self.range;
            }
            if self.low >= 1024 {
                self.put_bit(1);
                self.low -= 1024;
            } else if self.low < 512 {
                self.put_bit(0);
            } else {
                self.low -= 512;
                self.outstanding += 1;
            }
        }

        /// EncodeTerminate; a 1 also flushes (EncodeFlush), whose last bit is 1.
        pub(crate) fn terminate(&mut self, bin: u32) {
            self.range -= 2;
            if bin == 1 {
                self.low += self.range;
                self.range = 2;
                self.renorm();
                self.put_bit(((self.low >> 9) & 1) as u8);
                let two = ((self.low >> 7) & 3) | 1;
                self.bits.push(((two >> 1) & 1) as u8);
                self.bits.push((two & 1) as u8);
            } else {
                self.renorm();
            }
        }

        /// The written bits, then `byte_alignment()` zero bits, packed MSB first.
        pub(crate) fn bytes(&self) -> Vec<u8> {
            let mut out = vec![0u8; self.bits.len().div_ceil(8)];
            for (i, &b) in self.bits.iter().enumerate() {
                out[i / 8] |= b << (7 - i % 8);
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::encoder::ArithEncoder;
    use super::*;
    use proptest::prelude::*;

    /// 9.3.2.2 by hand: initValue 0 (slopeIdx 0, offsetIdx 0) at QP 63 clips preCtxState to
    /// 1; initValue 63 at QP 0 gives ((3 * -16) >> 1) + 127 = 103; CNU (35) is QP independent
    /// at 4*18+1 - ... and the shifts are (shiftIdx >> 2) + 2 and (shiftIdx & 3) + 3 + shift0.
    #[test]
    fn init_follows_9_3_2_2() {
        let c = Context::new(0, 0, 63);
        assert_eq!((c.p0, c.p1, c.shift0, c.shift1), (8, 128, 2, 5));
        // m = 7 - 4 = 3, n = 7 * 18 + 1 = 127: ((3 * (0 - 16)) >> 1) + 127 = 103.
        let c = Context::new(63, 15, 0);
        assert_eq!(
            (c.p0, c.p1, c.shift0, c.shift1),
            (103 << 3, 103 << 7, 5, 11)
        );
        // QP outside 0..=63 is clipped first: -5 acts as 0 and 70 as 63.
        assert_eq!(Context::new(63, 15, -5), Context::new(63, 15, 0));
        assert_eq!(Context::new(9, 4, 70), Context::new(9, 4, 63));
        // initValue 35 (CNU): slopeIdx 4 gives m = 0, so 3 * 18 + 1 = 55 at every QP.
        for qp in 0..64 {
            assert_eq!(Context::new(35, 0, qp).p0, 55 << 3);
        }
        // The upper clip at 127: slopeIdx 7, offsetIdx 7, QP 63: ((3 * 47) >> 1) + 127.
        assert_eq!(Context::new(63, 0, 63).p1, 127 << 7);
    }

    /// 9.3.4.3.2: the MPS and LPS range of a fresh context, against the equations evaluated
    /// by hand.
    #[test]
    fn lps_range_and_mps_by_hand() {
        // preCtxState 55: pState = 55*128 + 16*55*8 = 14080, valMps 0, LPS range
        // ((510 >> 5) * (14080 >> 9) >> 1) + 4 = (15 * 27 >> 1) + 4 = 206.
        let c = Context::new(35, 0, 30);
        assert_eq!(c.val_mps(), 0);
        assert_eq!(c.lps_range(510), 206);
        // preCtxState 103: pState = 103*128 + 16*824 = 26368, valMps 1,
        // (32767 - 26368) >> 9 = 12, range 256: (8 * 12 >> 1) + 4 = 52.
        let c = Context::new(63, 0, 0);
        assert_eq!(c.val_mps(), 1);
        assert_eq!(c.lps_range(256), 52);
    }

    /// 9.3.4.3.2.2 by hand: one 1 bin from preCtxState 55 with shiftIdx 0 (shift0 2,
    /// shift1 5).
    #[test]
    fn state_update_by_hand() {
        let mut c = Context::new(35, 0, 30);
        c.update(1);
        assert_eq!(c.p0, 440 - (440 >> 2) + (1023 >> 2));
        assert_eq!(c.p1, 7040 - (7040 >> 5) + (16383 >> 5));
        let mut c = Context::new(35, 0, 30);
        c.update(0);
        assert_eq!((c.p0, c.p1), (440 - 110, 7040 - 220));
        // Many 1s converge to the top of each range without overflow, many 0s to 0.
        let mut c = Context::new(35, 0, 30);
        for _ in 0..1000 {
            c.update(1);
        }
        assert!(c.p0 <= 1023 && c.p1 <= 16383 && c.val_mps() == 1);
        for _ in 0..1000 {
            c.update(0);
        }
        assert_eq!(c.val_mps(), 0);
    }

    #[test]
    fn init_rejects_short_data_and_offsets_510_511() {
        assert!(ArithDecoder::new(&[]).is_none());
        assert!(ArithDecoder::new(&[0xff]).is_none());
        // 9 bits 111111110 = 510 and 111111111 = 511.
        assert!(ArithDecoder::new(&[0xff, 0x00]).is_none());
        assert!(ArithDecoder::new(&[0xff, 0x80]).is_none());
        let d = ArithDecoder::new(&[0xfe, 0xff]).unwrap();
        assert_eq!((d.offset, d.range, d.end_bits()), (509, 510, 9));
    }

    #[derive(Debug, Clone)]
    enum Op {
        Decision(usize, u32),
        Bypass(u32),
        Terminate0,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0usize..4, 0u32..2).prop_map(|(c, b)| Op::Decision(c, b)),
            (0u32..2).prop_map(Op::Bypass),
            Just(Op::Terminate0),
        ]
    }

    fn contexts(inits: &[(u8, u8)], qp: i32) -> Vec<Context> {
        inits.iter().map(|&(v, s)| Context::new(v, s, qp)).collect()
    }

    proptest! {
        /// Encoder model (9.3.5) -> decoder: every bin comes back, the contexts end in the
        /// same state on both sides, and after the final terminate bin the decoder points at
        /// the end of the flushed bits.
        #[test]
        fn round_trip(
            ops in proptest::collection::vec(op(), 0..400),
            inits in proptest::collection::vec((0u8..64, 0u8..16), 4),
            qp in -10i32..80,
        ) {
            let mut enc = ArithEncoder::new();
            let mut ectx = contexts(&inits, qp);
            for o in &ops {
                match *o {
                    Op::Decision(c, b) => enc.decision(&mut ectx[c], b),
                    Op::Bypass(b) => enc.bypass(b),
                    Op::Terminate0 => enc.terminate(0),
                }
            }
            enc.terminate(1);
            let n_bits = enc.bits.len();
            let bytes = enc.bytes();
            let mut dec = ArithDecoder::new(&bytes).unwrap();
            let mut dctx = contexts(&inits, qp);
            for o in &ops {
                match *o {
                    Op::Decision(c, b) => prop_assert_eq!(dec.decision(&mut dctx[c]), Some(b)),
                    Op::Bypass(b) => prop_assert_eq!(dec.bypass(), Some(b)),
                    Op::Terminate0 => prop_assert_eq!(dec.terminate(), Some(0)),
                }
            }
            prop_assert_eq!(dec.terminate(), Some(1));
            prop_assert_eq!(&ectx, &dctx);
            prop_assert_eq!(dec.end_bits(), n_bits);
            prop_assert_eq!(enc.bits.last(), Some(&1));
        }

        /// The decoder never panics on arbitrary bytes and contexts, never reads past the data
        /// and keeps its range in 2..=510.
        #[test]
        fn decoder_total_on_garbage(
            data in proptest::collection::vec(any::<u8>(), 0..64),
            kinds in proptest::collection::vec(0u8..3, 0..600),
            init in 0u8..64, shift in 0u8..16, qp in -100i32..100,
        ) {
            let Some(mut d) = ArithDecoder::new(&data) else { return Ok(()); };
            let mut c = Context::new(init, shift, qp);
            for k in kinds {
                let r = match k {
                    0 => d.decision(&mut c),
                    1 => d.bypass(),
                    _ => d.terminate(),
                };
                if r.is_none() {
                    break;
                }
                prop_assert!(d.end_bits() <= data.len() * 8);
                prop_assert!(d.range >= 2 && d.range <= 510);
            }
        }
    }

    /// Truncating the encoded bytes anywhere: the decoder returns the same bins until a read
    /// runs out (`None`), and the whole data decodes every bin.
    #[test]
    fn truncation_gives_a_prefix() {
        let mut enc = ArithEncoder::new();
        let mut ctx = [Context::new(20, 5, 32), Context::new(50, 9, 32)];
        let mut want = Vec::new();
        for i in 0..300u32 {
            let b = (i * 7 + i / 3) % 3 % 2;
            if i.is_multiple_of(5) {
                enc.bypass(b);
            } else {
                enc.decision(&mut ctx[(i % 2) as usize], b);
            }
            want.push(b);
        }
        enc.terminate(1);
        let bytes = enc.bytes();
        for len in 0..=bytes.len() {
            let Some(mut d) = ArithDecoder::new(&bytes[..len]) else {
                assert!(len < 2);
                continue;
            };
            let mut ctx = [Context::new(20, 5, 32), Context::new(50, 9, 32)];
            let mut stopped = false;
            for (i, &b) in want.iter().enumerate() {
                let i = i as u32;
                let got = if i.is_multiple_of(5) {
                    d.bypass()
                } else {
                    d.decision(&mut ctx[(i % 2) as usize])
                };
                match got {
                    Some(g) => assert_eq!(g, b, "bin {i} at length {len}"),
                    None => {
                        stopped = true;
                        break;
                    }
                }
            }
            if len == bytes.len() {
                assert!(!stopped);
            }
        }
    }
}
