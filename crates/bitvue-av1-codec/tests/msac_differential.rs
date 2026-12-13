//! Differential tests of the AV1 symbol decoder against two independent references:
//!
//! - dav1d's `MsacContext` (`src/msac.c`, `src/msac.h`, the portable C path), transcribed below.
//!   Same window/refill design as `ArithmeticDecoder`, so the whole state `(rng, dif, cnt)` is
//!   compared after every read.
//! - The AV1 spec's symbol decoder (9.2.1-9.2.6: `init_symbol`, `read_symbol`, `read_bool`,
//!   `exit_symbol`), transcribed below. A different design: a 15-bit `SymbolValue` refilled bit by
//!   bit with `SymbolMaxBits` counting the bits left. Its `SymbolValue` must equal the top 16 bits
//!   of the window, and its exit conformance rule must agree with `padding_is_conformant`.
//!
//! The inputs are arbitrary bytes, not encoder output: short buffers, reads far past the end,
//! streams whose first bit is 1 (which no encoder writes). Both references keep decoding there,
//! and so must `ArithmeticDecoder`, up to the point where it refuses (its `cnt` floor), which must
//! only happen once the read is past what a conformant stream may use.
//!
//! The `SymbolDecoder` readers that build on the range decoder (literal bits, `NS(n)`, `delta_q`,
//! `delta_lf`, motion-vector differences, CfL alphas, the reduced partition symbols) are compared
//! against the matching dav1d `decode.c` code driven by the transcribed `MsacContext`.

use bitvue_av1_codec::{update_cdf, ArithmeticDecoder, CdfContext, SymbolDecoder};
use proptest::prelude::*;

// ------------------------------------------------------------------------------------------------
// Shared helpers
// ------------------------------------------------------------------------------------------------

/// xorshift64*.
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 16) % n
    }
}

/// A well-formed CDF in this crate's layout: `n` descending entries in `0..32768` ending in 0, then
/// the adaptation count.
fn random_cdf(rng: &mut Rng, n: usize, count: u16) -> Vec<u16> {
    let mut v: Vec<u16> = (0..n - 1).map(|_| rng.below(32768) as u16).collect();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v.push(0);
    v.push(count);
    v
}

/// One random CDF per alphabet size 2..=16, each with a random adaptation count.
fn random_contexts(rng: &mut Rng) -> Vec<Vec<u16>> {
    (2..=16)
        .map(|n| {
            let count = rng.below(33) as u16;
            random_cdf(rng, n, count)
        })
        .collect()
}

/// This crate's layout `[d_0 .. d_{N-2}, 0, count]` to dav1d's `[d_0 .. d_{N-2}, count]`.
fn to_dav1d(cdf: &[u16]) -> Vec<u16> {
    let n = cdf.len() - 1;
    let mut out = cdf[..n - 1].to_vec();
    out.push(cdf[n]);
    out
}

fn from_dav1d(d: &[u16]) -> Vec<u16> {
    let mut out = d[..d.len() - 1].to_vec();
    out.push(0);
    out.push(d[d.len() - 1]);
    out
}

/// Data shapes that stress the refill: random, all zeros (every byte inverts to 0xFF, the
/// largest value), all ones, a single byte.
fn data_for(rng: &mut Rng, case: u64) -> Vec<u8> {
    let len = match case % 5 {
        0 => 1,
        1 => 2,
        _ => 1 + rng.below(40) as usize,
    };
    match case % 7 {
        0 => vec![0x00; len],
        1 => vec![0xFF; len],
        _ => (0..len).map(|_| rng.next() as u8).collect(),
    }
}

// ------------------------------------------------------------------------------------------------
// dav1d `MsacContext`, transcribed from `src/msac.c` / `src/msac.h` (C path, 64-bit `ec_win`).
// ------------------------------------------------------------------------------------------------

const EC_WIN_SIZE: i32 = 64;

struct Msac<'a> {
    buf: &'a [u8],
    pos: usize,
    dif: u64,
    rng: u32,
    cnt: i32,
    allow_update_cdf: bool,
    /// Sum of the renormalisation shifts: the spec's "bits consumed".
    shifted: i64,
}

impl<'a> Msac<'a> {
    /// `dav1d_msac_init`.
    fn new(buf: &'a [u8], disable_cdf_update: bool) -> Self {
        let mut s = Self {
            buf,
            pos: 0,
            dif: 0,
            rng: 0x8000,
            cnt: -15,
            allow_update_cdf: !disable_cdf_update,
            shifted: 0,
        };
        s.refill();
        s
    }

    /// `ctx_refill`.
    fn refill(&mut self) {
        let mut c = EC_WIN_SIZE - self.cnt - 24;
        let mut dif = self.dif;
        loop {
            if self.pos >= self.buf.len() {
                // set remaining bits to 1;
                dif |= !(!0xffu64 << c);
                break;
            }
            dif |= u64::from(self.buf[self.pos] ^ 0xff) << c;
            self.pos += 1;
            c -= 8;
            if c < 0 {
                break;
            }
        }
        self.dif = dif;
        self.cnt = EC_WIN_SIZE - c - 24;
    }

    /// `ctx_norm`.
    fn norm(&mut self, dif: u64, rng: u32) {
        let d = 15 ^ (31 ^ rng.leading_zeros() as i32);
        let cnt = self.cnt;
        assert!(rng <= 65535);
        self.dif = dif << d;
        self.rng = rng << d;
        self.cnt = cnt - d;
        self.shifted += i64::from(d);
        // unsigned compare avoids redundant refills at eob
        if (cnt as u32) < (d as u32) {
            self.refill();
        }
    }

    /// `dav1d_msac_decode_bool_equi_c`.
    fn bool_equi(&mut self) -> bool {
        let r = self.rng;
        let mut dif = self.dif;
        let mut v = ((r >> 8) << 7) + 4;
        let vw = u64::from(v) << (EC_WIN_SIZE - 16);
        let ret = dif >= vw;
        if ret {
            dif -= vw;
            v = r - v;
        }
        self.norm(dif, v);
        !ret
    }

    /// `dav1d_msac_decode_bool_c`: `f` is the probability (Q15) that the bit is one.
    fn bool(&mut self, f: u32) -> bool {
        let r = self.rng;
        let mut dif = self.dif;
        let mut v = (((r >> 8) * (f >> 6)) >> 1) + 4;
        let vw = u64::from(v) << (EC_WIN_SIZE - 16);
        let ret = dif >= vw;
        if ret {
            dif -= vw;
            v = r - v;
        }
        self.norm(dif, v);
        !ret
    }

    /// `dav1d_msac_decode_symbol_adapt_c`; `cdf` in dav1d's layout, `n_symbols` = N - 1.
    fn symbol_adapt(&mut self, cdf: &mut [u16], n_symbols: usize) -> usize {
        let c = (self.dif >> (EC_WIN_SIZE - 16)) as u32;
        let r = self.rng >> 8;
        let (mut u, mut v, mut val);
        (v, val) = (self.rng, usize::MAX);
        assert!(n_symbols <= 15);
        assert!(cdf[n_symbols] <= 32);
        loop {
            val = val.wrapping_add(1);
            u = v;
            v = r * (u32::from(cdf[val]) >> 6);
            v >>= 7 - 6;
            v += 4 * (n_symbols - val) as u32;
            if c >= v {
                break;
            }
        }
        assert!(u <= self.rng);
        self.norm(self.dif - (u64::from(v) << (EC_WIN_SIZE - 16)), u - v);
        if self.allow_update_cdf {
            let count = cdf[n_symbols];
            let rate = 4 + (count >> 4) + u16::from(n_symbols > 2);
            for e in &mut cdf[..val] {
                *e += (32768 - *e) >> rate;
            }
            for e in &mut cdf[val..n_symbols] {
                *e -= *e >> rate;
            }
            cdf[n_symbols] = count + u16::from(count < 32);
        }
        val
    }

    /// `dav1d_msac_decode_bool_adapt_c`; `cdf` = `[p, count]`.
    fn bool_adapt(&mut self, cdf: &mut [u16]) -> bool {
        let bit = self.bool(u32::from(cdf[0]));
        if self.allow_update_cdf {
            let count = cdf[1];
            let rate = 4 + (count >> 4);
            if bit {
                cdf[0] += (32768 - cdf[0]) >> rate;
            } else {
                cdf[0] -= cdf[0] >> rate;
            }
            cdf[1] = count + u16::from(count < 32);
        }
        bit
    }

    /// The adaptive read dav1d uses for an N-symbol CDF held in this crate's layout: `bool_adapt`
    /// for N = 2, `symbol_adapt` otherwise.
    fn adapt(&mut self, ours: &mut [u16]) -> u8 {
        let mut d = to_dav1d(ours);
        let n = ours.len() - 1;
        let s = if n == 2 {
            usize::from(self.bool_adapt(&mut d))
        } else {
            self.symbol_adapt(&mut d, n - 1)
        };
        ours.copy_from_slice(&from_dav1d(&d));
        s as u8
    }

    /// `dav1d_msac_decode_bools`.
    fn bools(&mut self, n: u32) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | u32::from(self.bool_equi());
        }
        v
    }

    /// `dav1d_msac_decode_uniform`.
    fn uniform(&mut self, n: u32) -> u32 {
        let l = (31 - n.leading_zeros()) + 1;
        let m = (1 << l) - n;
        let v = self.bools(l - 1);
        if v < m {
            v
        } else {
            (v << 1) - m + u32::from(self.bool_equi())
        }
    }

    /// `decode_b`'s `delta_q` / `delta_lf` magnitude and sign (`src/decode.c`).
    fn delta(&mut self, cdf: &mut [u16]) -> i32 {
        let mut delta = i32::from(self.adapt(cdf));
        if delta == 3 {
            let n_bits = 1 + self.bools(3);
            delta = self.bools(n_bits) as i32 + 1 + (1 << n_bits);
        }
        if delta != 0 && self.bool_equi() {
            delta = -delta;
        }
        delta
    }
}

// ------------------------------------------------------------------------------------------------
// AV1 spec symbol decoder, transcribed from 9.2 (`init_symbol`, `read_symbol`, `exit_symbol`).
// ------------------------------------------------------------------------------------------------

struct SpecDecoder<'a> {
    data: &'a [u8],
    /// Bitstream position in bits (what `f(n)` has read).
    position: usize,
    symbol_value: u32,
    symbol_range: u32,
    symbol_max_bits: i64,
}

impl<'a> SpecDecoder<'a> {
    fn f(&mut self, n: usize) -> u32 {
        let mut x = 0;
        for _ in 0..n {
            let bit = (self.data[self.position / 8] >> (7 - self.position % 8)) & 1;
            x = 2 * x + u32::from(bit);
            self.position += 1;
        }
        x
    }

    /// `init_symbol(sz)` with `sz` = the whole buffer.
    fn new(data: &'a [u8]) -> Self {
        let sz = data.len();
        let mut s = Self {
            data,
            position: 0,
            symbol_value: 0,
            symbol_range: 0,
            symbol_max_bits: 0,
        };
        let num_bits = (sz * 8).min(15);
        let buf = s.f(num_bits);
        let padded_buf = buf << (15 - num_bits);
        s.symbol_value = ((1 << 15) - 1) ^ padded_buf;
        s.symbol_range = 1 << 15;
        s.symbol_max_bits = 8 * sz as i64 - 15;
        s
    }

    /// `read_symbol(cdf)` on the spec's own (ascending) layout: `cdf[i] = 32768 * P(x <= i)`.
    fn read_symbol(&mut self, cdf: &mut [u32], disable_cdf_update: bool) -> usize {
        let n = cdf.len() - 1;
        let mut cur = self.symbol_range;
        let mut prev;
        let mut symbol = usize::MAX;
        loop {
            symbol = symbol.wrapping_add(1);
            prev = cur;
            let f = (1 << 15) - cdf[symbol];
            cur = ((self.symbol_range >> 8) * (f >> 6)) >> (7 - 6);
            cur += 4 * (n - symbol - 1) as u32;
            if self.symbol_value >= cur {
                break;
            }
        }
        self.symbol_range = prev - cur;
        self.symbol_value -= cur;

        let bits = 15 - (31 - self.symbol_range.leading_zeros()) as i64;
        self.symbol_range <<= bits;
        let num_bits = bits.min(self.symbol_max_bits.max(0));
        let new_data = self.f(num_bits as usize);
        let padded_data = new_data << (bits - num_bits);
        self.symbol_value = padded_data ^ (((self.symbol_value + 1) << bits) - 1);
        self.symbol_max_bits -= bits;

        if !disable_cdf_update {
            let rate = 3
                + u32::from(cdf[n] > 15)
                + u32::from(cdf[n] > 31)
                + (31 - (n as u32).leading_zeros()).min(2);
            let mut tmp = 0;
            for (i, c) in cdf.iter_mut().enumerate().take(n - 1) {
                if i == symbol {
                    tmp = 1 << 15;
                }
                if tmp < *c {
                    *c -= (*c - tmp) >> rate;
                } else {
                    *c += (tmp - *c) >> rate;
                }
            }
            cdf[n] += u32::from(cdf[n] < 32);
        }
        symbol
    }

    /// `read_bool()`: a fresh `{1 << 14, 1 << 15, 0}` CDF each call.
    fn read_bool(&mut self) -> bool {
        self.read_symbol(&mut [1 << 14, 1 << 15, 0], true) == 1
    }

    /// The conformance requirements of `exit_symbol()`.
    fn exit_is_conformant(&self) -> bool {
        if self.symbol_max_bits < -14 {
            return false;
        }
        let trailing_bit_position = self.position as i64 - (self.symbol_max_bits + 15).min(15);
        let padding_end_position = self.position as i64 + self.symbol_max_bits.max(0);
        let bit = |x: i64| (self.data[x as usize / 8] >> (7 - x as usize % 8)) & 1;
        bit(trailing_bit_position) == 1
            && (trailing_bit_position + 1..padding_end_position).all(|x| bit(x) == 0)
    }
}

/// This crate's descending CDF to the spec's ascending one, and back.
fn to_spec(cdf: &[u16]) -> Vec<u32> {
    let n = cdf.len() - 1;
    let mut out: Vec<u32> = cdf[..n].iter().map(|&d| 32768 - u32::from(d)).collect();
    out.push(u32::from(cdf[n]));
    out
}

fn from_spec(cdf: &[u32]) -> Vec<u16> {
    let n = cdf.len() - 1;
    let mut out: Vec<u16> = cdf[..n].iter().map(|&c| (32768 - c) as u16).collect();
    out.push(cdf[n] as u16);
    out
}

/// Bits the decoder has consumed: `renorm_shift`, recovered from `bit_position`.
fn consumed_bits(d: &ArithmeticDecoder) -> i64 {
    (d.bit_position() + f64::from(d.range).log2()).round() as i64
}

// ------------------------------------------------------------------------------------------------
// Range decoder against both references
// ------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Op {
    /// Adaptive read of context `i`.
    Symbol(usize),
    /// `read_bool(prob)`, which is dav1d's `decode_bool(32768 - prob)`.
    Bool(u16),
    /// The equiprobable bit (`read_bool(16384)`).
    Equi,
}

fn random_ops(rng: &mut Rng, n_contexts: usize, len: usize) -> Vec<Op> {
    (0..len)
        .map(|_| match rng.below(4) {
            0 | 1 => Op::Symbol(rng.below(n_contexts as u64) as usize),
            2 => Op::Bool(1 + rng.below(32767) as u16),
            _ => Op::Equi,
        })
        .collect()
}

/// Runs `ops` on `ArithmeticDecoder` and on dav1d's `MsacContext` over `data`, comparing the
/// returned value, the whole state and the adapted CDFs after every read. Returns how many reads
/// both decoders made before `ArithmeticDecoder` refused (all of them if it never did).
fn run_against_dav1d(data: &[u8], contexts: &[Vec<u16>], ops: &[Op], adapt: bool) -> usize {
    let mut ours = ArithmeticDecoder::new(data).unwrap();
    ours.set_allow_update_cdf(adapt);
    let mut msac = Msac::new(data, !adapt);
    assert_eq!(
        (ours.range, ours.value as u64, ours.cnt),
        (msac.rng, msac.dif, msac.cnt),
        "init over {data:02x?}"
    );
    let mut our_cdfs = contexts.to_vec();
    let mut ref_cdfs = contexts.to_vec();
    for (i, op) in ops.iter().enumerate() {
        let got = match *op {
            Op::Symbol(c) => ours.read_symbol_adaptive(&mut our_cdfs[c]),
            Op::Bool(p) => ours.read_bool(p).map(u8::from),
            Op::Equi => ours.read_bool(16384).map(u8::from),
        };
        let want = match *op {
            Op::Symbol(c) => msac.adapt(&mut ref_cdfs[c]),
            Op::Bool(p) => u8::from(msac.bool(32768 - u32::from(p))),
            Op::Equi => u8::from(msac.bool_equi()),
        };
        let Ok(got) = got else {
            // `ArithmeticDecoder` stops once `cnt` would drop under its floor, which only happens
            // after the data has run out. The spec allows at most 14 bits of padding to be used.
            let max_bits = 8 * data.len() as i64 - 15 - msac.shifted;
            assert!(
                max_bits < -14,
                "refused read #{i} ({op:?}) with SymbolMaxBits {max_bits}, data {data:02x?}"
            );
            return i;
        };
        assert_eq!(got, want, "read #{i} ({op:?}), data {data:02x?}");
        assert_eq!(
            (ours.range, ours.value as u64, ours.cnt),
            (msac.rng, msac.dif, msac.cnt),
            "state after read #{i} ({op:?}), data {data:02x?}"
        );
        if let Op::Symbol(c) = *op {
            assert_eq!(our_cdfs[c], ref_cdfs[c], "cdf after read #{i}");
        }
    }
    ops.len()
}

/// The whole state of `ArithmeticDecoder` matches dav1d's after every read, on arbitrary bytes
/// (including streams no encoder writes and reads hundreds of bits past the end), for every
/// alphabet size, with and without adaptation.
#[test]
fn arithmetic_decoder_matches_dav1d_msac_read_for_read() {
    let mut refused = 0;
    for case in 0..3000u64 {
        let mut rng = Rng::new(case);
        let data = data_for(&mut rng, case);
        let contexts = random_contexts(&mut rng);
        let len = 1 + rng.below(300) as usize;
        let ops = random_ops(&mut rng, contexts.len(), len);
        let done = run_against_dav1d(&data, &contexts, &ops, case % 3 != 0);
        refused += usize::from(done < ops.len());
    }
    // Both branches of the run were taken: some decodes went far enough past the end of the data
    // for `ArithmeticDecoder` to refuse, others did not.
    assert!(refused > 100 && refused < 2900, "{refused} refusals");
}

proptest! {
    /// The same comparison with shrinking: any byte string, any CDFs, any read sequence.
    #[test]
    fn prop_arithmetic_decoder_matches_dav1d_msac(
        data in prop::collection::vec(any::<u8>(), 1..24),
        seed in any::<u64>(),
        len in 1usize..200,
        adapt in any::<bool>(),
    ) {
        let mut rng = Rng::new(seed);
        let contexts = random_contexts(&mut rng);
        let ops = random_ops(&mut rng, contexts.len(), len);
        run_against_dav1d(&data, &contexts, &ops, adapt);
    }
}

/// `ArithmeticDecoder` against the spec's own decoder: the same symbols and CDFs, `SymbolRange`
/// equal to `range`, `SymbolValue` equal to the top 16 bits of the window, `SymbolMaxBits` equal
/// to the data bits minus the bits consumed -- and `padding_is_conformant` agreeing with the
/// conformance rule of `exit_symbol` wherever the decode stops.
#[test]
fn arithmetic_decoder_matches_the_spec_symbol_decoder() {
    let (mut conformant, mut checked) = (0, 0);
    for case in 0..3000u64 {
        let mut rng = Rng::new(case ^ 0x5eed);
        let data = data_for(&mut rng, case);
        let adapt = case % 3 != 0;
        let mut contexts = random_contexts(&mut rng);
        let mut spec_contexts: Vec<Vec<u32>> = contexts.iter().map(|c| to_spec(c)).collect();
        let len = 1 + rng.below(200) as usize;
        let ops = random_ops(&mut rng, contexts.len(), len);

        let mut ours = ArithmeticDecoder::new(&data).unwrap();
        ours.set_allow_update_cdf(adapt);
        let mut spec = SpecDecoder::new(&data);
        for (i, op) in ops.iter().enumerate() {
            let got = match *op {
                Op::Symbol(c) => ours.read_symbol_adaptive(&mut contexts[c]),
                Op::Bool(p) => ours.read_bool(p).map(u8::from),
                Op::Equi => ours.read_bool(16384).map(u8::from),
            };
            let want = match *op {
                Op::Symbol(c) => spec.read_symbol(&mut spec_contexts[c], !adapt) as u8,
                Op::Bool(p) => {
                    let mut cdf = [u32::from(p), 1 << 15, 0];
                    spec.read_symbol(&mut cdf, true) as u8
                }
                Op::Equi => u8::from(spec.read_bool()),
            };
            let Ok(got) = got else {
                assert!(spec.symbol_max_bits < -14, "case {case}: refused read #{i}");
                break;
            };
            assert_eq!(got, want, "case {case}, read #{i} ({op:?})");
            assert_eq!(ours.range, spec.symbol_range, "case {case}, read #{i}");
            assert_eq!(
                (ours.value >> 48) as u32,
                spec.symbol_value,
                "case {case}, read #{i}"
            );
            assert_eq!(
                8 * data.len() as i64 - 15 - consumed_bits(&ours),
                spec.symbol_max_bits,
                "case {case}, read #{i}"
            );
            if let Op::Symbol(c) = *op {
                assert_eq!(contexts[c], from_spec(&spec_contexts[c]), "case {case}");
            }
            let want_exit = spec.exit_is_conformant();
            assert_eq!(
                ours.padding_is_conformant(),
                want_exit,
                "case {case}: exit after read #{i}, data {data:02x?}"
            );
            checked += 1;
            conformant += usize::from(want_exit);
        }
    }
    // The conformant exits are rare on random data but must be exercised.
    assert!(
        conformant > 20,
        "{conformant} conformant exits of {checked}"
    );
}

/// `padding_is_conformant` before any symbol is read (a tile with nothing coded: its trailing
/// bit is the very first bit) agrees with `exit_symbol`, for every 1- and 2-byte tile.
#[test]
fn padding_before_the_first_symbol_follows_the_spec() {
    let mut conformant = Vec::new();
    for len in 1..=2usize {
        for v in 0..1u32 << (8 * len) {
            let data: Vec<u8> = (0..len).map(|i| (v >> (8 * i)) as u8).collect();
            let ours = ArithmeticDecoder::new(&data)
                .unwrap()
                .padding_is_conformant();
            assert_eq!(
                ours,
                SpecDecoder::new(&data).exit_is_conformant(),
                "{data:02x?}"
            );
            if ours {
                conformant.push(data);
            }
        }
    }
    assert_eq!(conformant, [vec![0x80], vec![0x80, 0x00]]);
}

/// The spec's adaptation and `update_cdf` agree on every symbol of every alphabet size, at every
/// adaptation count, including the extreme CDF values 0 and 32767.
#[test]
fn update_cdf_matches_the_spec_at_extreme_values() {
    for n in 2..=16usize {
        for count in [0u16, 15, 16, 31, 32] {
            for fill in [0u16, 1, 32767] {
                for symbol in 0..n {
                    let mut ours = vec![fill; n + 1];
                    ours[n - 1] = 0;
                    ours[n] = count;
                    let mut spec = to_spec(&ours);
                    // Run the spec's update alone: a decode would pick its own symbol.
                    let rate = 3
                        + u32::from(spec[n] > 15)
                        + u32::from(spec[n] > 31)
                        + (31 - (n as u32).leading_zeros()).min(2);
                    let mut tmp = 0;
                    for (i, c) in spec.iter_mut().enumerate().take(n - 1) {
                        if i == symbol {
                            tmp = 1 << 15;
                        }
                        if tmp < *c {
                            *c -= (*c - tmp) >> rate;
                        } else {
                            *c += (tmp - *c) >> rate;
                        }
                    }
                    spec[n] += u32::from(spec[n] < 32);
                    update_cdf(&mut ours, symbol as u8);
                    assert_eq!(ours, from_spec(&spec), "n={n} count={count} fill={fill}");
                }
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------
// `SymbolDecoder` readers against dav1d's `decode.c`
// ------------------------------------------------------------------------------------------------

fn random_bytes(rng: &mut Rng) -> Vec<u8> {
    // Starts with a 0 bit like every encoder output, and long enough that no test reads past the
    // end.
    let len = 512 + rng.below(64) as usize;
    let mut v: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
    v[0] &= 0x7f;
    v
}

/// `read_bools_n`, `read_uniform` and `read_bool_equi` are dav1d's `decode_bools`,
/// `decode_uniform` and `decode_bool_equi`, for every `n` the syntax uses.
#[test]
fn literal_and_uniform_reads_match_dav1d() {
    for seed in 0..400u64 {
        let mut rng = Rng::new(seed);
        let data = random_bytes(&mut rng);
        let mut ours = SymbolDecoder::new(&data).unwrap();
        let mut msac = Msac::new(&data, false);
        for i in 0..60 {
            match rng.below(3) {
                0 => {
                    let n = rng.below(17) as u32;
                    assert_eq!(ours.read_bools_n(n).unwrap(), msac.bools(n), "#{i} L({n})");
                }
                1 => {
                    let n = 2 + rng.below(255) as u32;
                    assert_eq!(
                        ours.read_uniform(n).unwrap(),
                        msac.uniform(n),
                        "#{i} NS({n})"
                    );
                }
                _ => assert_eq!(ours.read_bool_equi().unwrap(), msac.bool_equi()),
            }
            assert_eq!(ours.decoder.range, msac.rng, "seed {seed} #{i}");
        }
    }
}

/// `NS(n)` stays in `0..n` and covers it: every value of a small alphabet comes up.
#[test]
fn read_uniform_covers_its_whole_range() {
    for n in [2u32, 3, 5, 7, 8, 9, 255] {
        let mut seen = vec![false; n as usize];
        for seed in 0..200u64 {
            let data = random_bytes(&mut Rng::new(seed ^ u64::from(n)));
            let mut d = SymbolDecoder::new(&data).unwrap();
            for _ in 0..8 {
                let v = d.read_uniform(n).unwrap();
                assert!(v < n, "NS({n}) gave {v}");
                seen[v as usize] = true;
            }
        }
        assert!(seen.iter().all(|&s| s), "NS({n}) missed {seen:?}");
    }
}

/// `read_delta_q` and `read_delta_lf` are `decode_b`'s delta blocks: the small values, the Golomb
/// extension (`n_bits` 1..=8, the largest magnitude 512 + 255 + 1) and the sign.
#[test]
fn delta_q_and_delta_lf_match_dav1d() {
    let (mut extended, mut negative) = (0, 0);
    for seed in 0..600u64 {
        let mut rng = Rng::new(seed);
        let data = random_bytes(&mut rng);
        let mut ours = SymbolDecoder::new(&data).unwrap();
        // Flat CDFs make the Golomb extension (symbol 3) common.
        let flat = random_cdf(&mut rng, 4, 0);
        ours.cdf_context
            .get_delta_q_cdf_mut()
            .copy_from_slice(&flat);
        for i in 0..5 {
            ours.cdf_context
                .get_delta_lf_cdf_mut(i)
                .copy_from_slice(&flat);
        }
        let mut reference = ours.cdf_context.clone();
        let mut msac = Msac::new(&data, false);
        for i in 0..12 {
            let (got, want) = if i % 2 == 0 {
                (
                    ours.read_delta_q().unwrap(),
                    msac.delta(reference.get_delta_q_cdf_mut()),
                )
            } else {
                let idx = rng.below(5) as usize;
                (
                    ours.read_delta_lf(idx).unwrap(),
                    msac.delta(reference.get_delta_lf_cdf_mut(idx)),
                )
            };
            assert_eq!(i32::from(got), want, "seed {seed} #{i}");
            assert!(want.abs() <= 512 + 255 + 1);
            extended += usize::from(want.abs() > 2);
            negative += usize::from(want < 0);
        }
        assert_eq!(ours.decoder.range, msac.rng);
        assert_eq!(
            ours.cdf_context.get_delta_q_cdf_mut(),
            reference.get_delta_q_cdf_mut()
        );
    }
    assert!(extended > 200 && negative > 200, "{extended} {negative}");
}

/// dav1d's `read_mv_component_diff` (`src/decode.c`), on CDFs held in this crate's layout.
#[allow(clippy::needless_range_loop)] // dav1d's loop, kept as written
fn dav1d_mv_component_diff(msac: &mut Msac, cdf: &mut CdfContext, comp: usize, mv_prec: i8) -> i32 {
    let c = cdf.get_mv_component_cdfs_mut(comp);
    let sign = msac.adapt(&mut c.sign) == 1;
    let cl = msac.adapt(&mut c.classes) as i32;
    let (mut fp, mut hp) = (3, 1);
    let up;
    if cl == 0 {
        up = i32::from(msac.adapt(&mut c.class0));
        if mv_prec >= 0 {
            fp = i32::from(msac.adapt(&mut c.class0_fp[up as usize]));
            if mv_prec > 0 {
                hp = i32::from(msac.adapt(&mut c.class0_hp));
            }
        }
    } else {
        let mut bits = 1 << cl;
        for n in 0..cl as usize {
            bits |= i32::from(msac.adapt(&mut c.class_n[n])) << n;
        }
        up = bits;
        if mv_prec >= 0 {
            fp = i32::from(msac.adapt(&mut c.class_n_fp));
            if mv_prec > 0 {
                hp = i32::from(msac.adapt(&mut c.class_n_hp));
            }
        }
    }
    let diff = ((up << 3) | (fp << 1) | hp) + 1;
    if sign {
        -diff
    } else {
        diff
    }
}

/// `read_mv_joint` + `read_mv_component_diff` are `read_mv_residual`, for all three precisions,
/// with the class CDF flattened so every magnitude class (up to 10) comes up.
#[test]
fn mv_residual_matches_dav1d() {
    let mut classes_seen = [false; 11];
    for seed in 0..500u64 {
        let mut rng = Rng::new(seed);
        let data = random_bytes(&mut rng);
        let mut ours = SymbolDecoder::new(&data).unwrap();
        for comp in 0..2 {
            let c = ours.cdf_context.get_mv_component_cdfs_mut(comp);
            c.classes = random_cdf(&mut rng, 11, 0);
        }
        let mut reference = ours.cdf_context.clone();
        let mut msac = Msac::new(&data, false);
        let mv_prec = [-1i8, 0, 1][seed as usize % 3];
        for i in 0..6 {
            let joint = ours.read_mv_joint().unwrap();
            assert_eq!(joint, msac.adapt(reference.get_mv_joint_cdf_mut()), "#{i}");
            for comp in [0usize, 1] {
                // MV_JOINT_V = 2 covers the vertical component (0), MV_JOINT_H = 1 the other.
                if joint & (2 >> comp) == 0 {
                    continue;
                }
                let got = ours.read_mv_component_diff(comp, mv_prec).unwrap();
                let want = dav1d_mv_component_diff(&mut msac, &mut reference, comp, mv_prec);
                assert_eq!(got, want, "seed {seed} #{i} comp {comp} prec {mv_prec}");
                let mag = (want.abs() - 1) >> 3;
                let class = if mag < 2 {
                    0
                } else {
                    31 - (mag as u32).leading_zeros()
                };
                classes_seen[class as usize] = true;
                if mv_prec < 0 {
                    assert_eq!(want.abs() & 7, 0, "integer MV has no fraction: {want}");
                }
            }
        }
        assert_eq!(ours.decoder.range, msac.rng);
    }
    assert!(classes_seen.iter().all(|&s| s), "{classes_seen:?}");
}

/// `read_cfl_alphas` is `decode_b`'s CfL block: all 8 sign pairs, each present alpha 1..=16 with
/// its sign, the absent one 0.
#[test]
fn cfl_alphas_match_dav1d() {
    let mut pairs = std::collections::HashSet::new();
    for seed in 0..400u64 {
        let mut rng = Rng::new(seed);
        let data = random_bytes(&mut rng);
        let mut ours = SymbolDecoder::new(&data).unwrap();
        let sign_cdf = random_cdf(&mut rng, 8, 0);
        ours.cdf_context
            .get_cfl_sign_cdf_mut()
            .copy_from_slice(&sign_cdf);
        let mut reference = ours.cdf_context.clone();
        let mut msac = Msac::new(&data, false);
        for _ in 0..4 {
            let got = ours.read_cfl_alphas().unwrap();
            let sign = i32::from(msac.adapt(reference.get_cfl_sign_cdf_mut())) + 1;
            let sign_u = (sign * 0x56) >> 8;
            let sign_v = sign - sign_u * 3;
            let mut alpha = |s: i32, other: i32| {
                if s == 0 {
                    return 0;
                }
                let ctx = (i32::from(s == 2) * 3 + other) as u8;
                let a = i32::from(msac.adapt(reference.get_cfl_alpha_cdf_mut(ctx))) + 1;
                if s == 1 {
                    -a
                } else {
                    a
                }
            };
            let want_u = alpha(sign_u, sign_v);
            let want_v = alpha(sign_v, sign_u);
            assert_eq!((i32::from(got.0), i32::from(got.1)), (want_u, want_v));
            assert!(
                want_u != 0 || want_v != 0,
                "the all-zero pair is not codable"
            );
            pairs.insert((sign_u, sign_v));
        }
        assert_eq!(ours.decoder.range, msac.rng);
    }
    assert_eq!(pairs.len(), 8, "{pairs:?}");
}

/// The reduced partition reads at the right and bottom frame edges are dav1d's
/// `gather_top_partition_prob` / `gather_left_partition_prob` fed to `decode_bool`, with no CDF
/// update; with neither rows nor columns nothing is read.
#[test]
fn edge_partition_reads_match_dav1d_gather() {
    // dav1d's partition CDFs are in its layout with `PARTITION_*` indices; this crate's are the
    // same values with an extra trailing 0. `bl` is 128x128 for log2 = 7.
    fn gather_top(d: &[u16], is_128: bool) -> u32 {
        let at = |i: usize| u32::from(*d.get(i).unwrap_or(&0));
        let mut out = at(1).wrapping_sub(at(4)).wrapping_add(at(5));
        if !is_128 {
            out = out.wrapping_add(at(8)).wrapping_sub(at(7));
        }
        out
    }
    fn gather_left(d: &[u16], is_128: bool) -> u32 {
        let at = |i: usize| u32::from(*d.get(i).unwrap_or(&0));
        let mut out = at(0).wrapping_sub(at(1));
        out = out.wrapping_add(at(2)).wrapping_sub(at(6));
        if !is_128 {
            out = out.wrapping_add(at(7)).wrapping_sub(at(8));
        }
        out
    }
    let mut outcomes = std::collections::HashSet::new();
    for seed in 0..300u64 {
        let mut rng = Rng::new(seed);
        let data = random_bytes(&mut rng);
        let mut ours = SymbolDecoder::new(&data).unwrap();
        let mut reference = ours.cdf_context.clone();
        let mut msac = Msac::new(&data, false);
        for i in 0..40 {
            let log2 = 4 + rng.below(4) as u8;
            let ctx = rng.below(4) as u8;
            let (has_rows, has_cols) = match rng.below(3) {
                0 => (true, false),
                1 => (false, true),
                _ => (false, false),
            };
            let got = ours.read_partition(log2, ctx, has_rows, has_cols).unwrap();
            let d = to_dav1d(reference.get_partition_cdf_mut(log2, ctx));
            let want = if has_cols {
                if msac.bool(gather_top(&d, log2 == 7)) {
                    3
                } else {
                    1
                }
            } else if has_rows {
                if msac.bool(gather_left(&d, log2 == 7)) {
                    3
                } else {
                    2
                }
            } else {
                3
            };
            assert_eq!(
                got, want,
                "seed {seed} #{i} log2 {log2} rows {has_rows} cols {has_cols}"
            );
            assert_eq!(ours.decoder.range, msac.rng);
            outcomes.insert(got);
        }
        // Edge reads never adapt the partition CDFs.
        for log2 in 4..=7u8 {
            for ctx in 0..4u8 {
                assert_eq!(
                    ours.cdf_context.get_partition_cdf_mut(log2, ctx),
                    reference.get_partition_cdf_mut(log2, ctx)
                );
            }
        }
    }
    assert_eq!(outcomes.len(), 3, "{outcomes:?}");
}

/// One adaptive read of `cdf_of`'s CDF on `r`, the symbol as `i32`.
fn adaptive(r: &mut SymbolDecoder, cdf_of: impl FnOnce(&mut CdfContext) -> &mut [u16]) -> i32 {
    let cdf = cdf_of(&mut r.cdf_context);
    i32::from(r.decoder.read_symbol_adaptive(cdf).unwrap())
}

/// Every single-symbol reader is one adaptive read of the CDF its arguments select, mapped to
/// the syntax element's value the way dav1d's `decode_b` maps it (`== 1` for most flags,
/// `wedge_comp`'s `== 0`, `pal_size`'s `+ 2`, `angle_delta`'s `- 3`, the `inter_mode` tree,
/// `tx_size`'s depth). Each reader runs against a reference decoder on the same bytes; the values,
/// the decoder states and the adapted CDFs must match, with random contexts in range.
#[test]
fn single_symbol_readers_map_their_cdf_read_like_dav1d() {
    use bitvue_av1_codec::tile::BlockSize;
    type Ours = fn(&mut SymbolDecoder, &mut Rng, &mut [u8; 4]) -> i32;
    type Want = fn(&mut SymbolDecoder, &[u8; 4]) -> i32;
    fn b(x: bool) -> i32 {
        i32::from(x)
    }
    let cases: Vec<(&str, Ours, Want)> = vec![
        (
            "skip",
            |d, g, a| {
                a[0] = g.below(3) as u8;
                b(d.read_skip(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_skip_cdf_mut(a[0])) == 1),
        ),
        (
            "skip_mode",
            |d, g, a| {
                a[0] = g.below(3) as u8;
                b(d.read_skip_mode(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_skip_mode_cdf_mut(a[0])) == 1),
        ),
        (
            "is_inter",
            |d, g, a| {
                a[0] = g.below(4) as u8;
                b(d.read_is_inter(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_intra_cdf_mut(a[0])) == 1),
        ),
        (
            "motion_mode",
            |d, g, a| {
                a[0] = g.below(17) as u8;
                i32::from(d.read_motion_mode(a[0]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_motion_mode_cdf_mut(a[0])),
        ),
        (
            "obmc",
            |d, g, a| {
                a[0] = g.below(17) as u8;
                b(d.read_obmc(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_obmc_cdf_mut(a[0])) == 1),
        ),
        (
            "interintra",
            |d, g, a| {
                a[0] = g.below(4) as u8;
                b(d.read_interintra(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_interintra_cdf_mut(a[0])) == 1),
        ),
        (
            "interintra_mode",
            |d, g, a| {
                a[0] = g.below(4) as u8;
                i32::from(d.read_interintra_mode(a[0]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_interintra_mode_cdf_mut(a[0])),
        ),
        (
            "interintra_wedge",
            |d, g, a| {
                a[0] = g.below(7) as u8;
                b(d.read_interintra_wedge(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_interintra_wedge_cdf_mut(a[0])) == 1),
        ),
        (
            "wedge_idx",
            |d, g, a| {
                a[0] = g.below(9) as u8;
                i32::from(d.read_wedge_idx(a[0]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_wedge_idx_cdf_mut(a[0])),
        ),
        (
            "wedge_comp",
            |d, g, a| {
                a[0] = g.below(9) as u8;
                b(d.read_wedge_comp(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_wedge_comp_cdf_mut(a[0])) == 0),
        ),
        (
            "mask_comp",
            |d, g, a| {
                a[0] = g.below(6) as u8;
                b(d.read_mask_comp(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_mask_comp_cdf_mut(a[0])) == 1),
        ),
        (
            "jnt_comp",
            |d, g, a| {
                a[0] = g.below(6) as u8;
                b(d.read_jnt_comp(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_jnt_comp_cdf_mut(a[0])) == 1),
        ),
        (
            "filter",
            |d, g, a| {
                a[0] = g.below(2) as u8;
                a[1] = g.below(8) as u8;
                i32::from(d.read_filter(a[0], a[1]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_filter_cdf_mut(a[0], a[1])),
        ),
        (
            "drl_bit",
            |d, g, a| {
                a[0] = g.below(3) as u8;
                b(d.read_drl_bit(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_drl_bit_cdf_mut(a[0])) == 1),
        ),
        (
            "seg_pred",
            |d, g, a| {
                a[0] = g.below(3) as u8;
                b(d.read_seg_pred(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_seg_pred_cdf_mut(a[0])) == 1),
        ),
        (
            "segment_id_diff",
            |d, g, a| {
                a[0] = g.below(3) as u8;
                i32::from(d.read_segment_id_diff(a[0]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_seg_id_cdf_mut(a[0])),
        ),
        (
            "use_intrabc",
            |d, _, _| b(d.read_use_intrabc().unwrap()),
            |r, _| b(adaptive(r, |c| c.get_use_intrabc_cdf_mut()) == 1),
        ),
        (
            "has_palette_y",
            |d, g, a| {
                a[0] = g.below(7) as u8;
                a[1] = g.below(3) as u8;
                b(d.read_has_palette_y(a[0], a[1]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_pal_y_cdf_mut(a[0], a[1])) == 1),
        ),
        (
            "has_palette_uv",
            |d, g, a| {
                a[0] = g.below(2) as u8;
                b(d.read_has_palette_uv(a[0]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_pal_uv_cdf_mut(a[0])) == 1),
        ),
        (
            "pal_size",
            |d, g, a| {
                a[0] = g.below(2) as u8;
                a[1] = g.below(7) as u8;
                i32::from(d.read_pal_size(a[0].into(), a[1]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_pal_sz_cdf_mut(a[0].into(), a[1])) + 2,
        ),
        (
            "color_map_index",
            |d, g, a| {
                a[0] = g.below(2) as u8;
                a[1] = 2 + g.below(7) as u8;
                a[2] = g.below(5) as u8;
                i32::from(d.read_color_map_index(a[0].into(), a[1], a[2]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_color_map_cdf_mut(a[0].into(), a[1], a[2])),
        ),
        (
            "restore_switchable",
            |d, _, _| i32::from(d.read_restore_switchable().unwrap()),
            |r, _| adaptive(r, |c| c.get_restore_switchable_cdf_mut()),
        ),
        (
            "restore_wiener",
            |d, _, _| b(d.read_restore_wiener().unwrap()),
            |r, _| b(adaptive(r, |c| c.get_restore_wiener_cdf_mut()) == 1),
        ),
        (
            "restore_sgrproj",
            |d, _, _| b(d.read_restore_sgrproj().unwrap()),
            |r, _| b(adaptive(r, |c| c.get_restore_sgrproj_cdf_mut()) == 1),
        ),
        (
            "kf_y_mode",
            |d, g, a| {
                a[0] = g.below(5) as u8;
                a[1] = g.below(5) as u8;
                i32::from(d.read_intra_mode(a[0], a[1]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_kfym_cdf_mut(a[0], a[1])),
        ),
        (
            "y_mode",
            |d, g, a| {
                a[0] = g.below(4) as u8;
                i32::from(d.read_intra_mode_inter_frame(a[0]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_y_mode_cdf_mut(a[0])),
        ),
        (
            "angle_delta",
            |d, g, a| {
                a[0] = g.below(8) as u8;
                i32::from(d.read_angle_delta(a[0]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_angle_delta_cdf_mut(a[0])) - 3,
        ),
        (
            "uv_mode",
            |d, g, a| {
                a[0] = g.below(2) as u8;
                a[1] = g.below(13) as u8;
                i32::from(d.read_uv_mode(a[0] == 1, a[1]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_uv_mode_cdf_mut(a[0] == 1, a[1])),
        ),
        (
            "use_filter_intra",
            |d, g, a| {
                a[0] = g.below(3) as u8;
                b(d.read_use_filter_intra(
                    [
                        BlockSize::Block8x8,
                        BlockSize::Block16x32,
                        BlockSize::Block32x32,
                    ][a[0] as usize],
                )
                .unwrap())
            },
            |r, a| {
                b(adaptive(r, |c| {
                    c.get_use_filter_intra_cdf_mut(
                        [
                            BlockSize::Block8x8,
                            BlockSize::Block16x32,
                            BlockSize::Block32x32,
                        ][a[0] as usize],
                    )
                }) == 1)
            },
        ),
        (
            "filter_intra_mode",
            |d, _, _| i32::from(d.read_filter_intra_mode().unwrap()),
            |r, _| adaptive(r, |c| c.get_filter_intra_mode_cdf_mut()),
        ),
        (
            "compound_mode",
            |d, g, a| {
                a[0] = g.below(8) as u8;
                i32::from(d.read_compound_mode(a[0]).unwrap())
            },
            |r, a| adaptive(r, |c| c.get_compound_mode_cdf_mut(a[0])),
        ),
        (
            "inter_mode",
            |d, g, a| {
                a[0] = g.below(6) as u8;
                a[1] = g.below(2) as u8;
                a[2] = g.below(6) as u8;
                let ctx = u16::from(a[2]) << 4 | u16::from(a[1]) << 3 | u16::from(a[0]);
                i32::from(d.read_inter_mode(ctx).unwrap())
            },
            |r, a| {
                // dav1d `decode_b`: NEWMV unless the newmv bit; GLOBALMV unless the globalmv bit;
                // then NEARMV (2) on the refmv bit, NEARESTMV (1) otherwise.
                if adaptive(r, |c| c.get_newmv_mode_cdf_mut(a[0])) == 0 {
                    return 0;
                }
                if adaptive(r, |c| c.get_globalmv_mode_cdf_mut(a[1])) == 0 {
                    return 3;
                }
                if adaptive(r, |c| c.get_refmv_mode_cdf_mut(a[2])) == 1 {
                    2
                } else {
                    1
                }
            },
        ),
        (
            "tx_size",
            |d, g, a| {
                a[0] = g.below(5) as u8;
                a[1] = g.below(3) as u8;
                i32::from(d.read_tx_size(a[0], a[1]).unwrap())
            },
            |r, a| {
                if a[0] == 0 {
                    0
                } else {
                    i32::from(a[0]) - adaptive(r, |c| c.get_txsz_cdf_mut(a[0].into(), a[1]))
                }
            },
        ),
        (
            "txfm_split",
            |d, g, a| {
                a[0] = g.below(7) as u8;
                a[1] = g.below(3) as u8;
                b(d.read_txfm_split(a[0], a[1]).unwrap())
            },
            |r, a| b(adaptive(r, |c| c.get_txpart_cdf_mut(a[0], a[1])) == 1),
        ),
    ];
    for (name, ours, want) in cases {
        let mut values = std::collections::HashSet::new();
        for seed in 0..20u64 {
            let mut rng = Rng::new(seed);
            let data = random_bytes(&mut rng);
            let mut d = SymbolDecoder::new(&data).unwrap();
            let mut r = SymbolDecoder::new(&data).unwrap();
            for i in 0..40 {
                let mut args = [0u8; 4];
                let got = ours(&mut d, &mut rng, &mut args);
                assert_eq!(
                    got,
                    want(&mut r, &args),
                    "{name} seed {seed} read {i} args {args:?}"
                );
                assert_eq!(
                    (d.decoder.range, d.decoder.value),
                    (r.decoder.range, r.decoder.value),
                    "{name}"
                );
                values.insert(got);
            }
            assert_eq!(
                format!("{:?}", d.cdf_context),
                format!("{:?}", r.cdf_context),
                "{name}"
            );
        }
        assert!(values.len() >= 2, "{name}: only {values:?} came up");
    }
}

/// A chroma transform block whose `all_zero` flag reads 1 stops there with `all_zero` set and
/// nothing else read; one whose flag reads 0 goes on to the coefficients with `all_zero` clear.
/// The flag is one adaptive read of the 4x4 chroma `txb_skip` CDF of the context passed in.
#[test]
fn a_chroma_block_reports_the_all_zero_flag_it_read() {
    use bitvue_av1_codec::symbol::TxClass1d;
    let mut seen = [0usize; 2];
    for seed in 0..200u64 {
        let mut rng = Rng::new(seed);
        let data = random_bytes(&mut rng);
        let ctx = rng.below(6) as u8;
        let mut d = SymbolDecoder::new(&data).unwrap();
        let mut r = SymbolDecoder::new(&data).unwrap();
        let flag = adaptive(&mut r, |c| c.get_txb_skip_cdf_chroma_mut(0, ctx));
        let stats = d
            .read_chroma_residual_block(4, 4, ctx, 0, TxClass1d::TwoD)
            .unwrap();
        assert_eq!(stats.all_zero, flag == 1, "seed {seed}");
        if stats.all_zero {
            let only_the_flag = bitvue_av1_codec::symbol::ResidualBlockStats {
                all_zero: true,
                ..Default::default()
            };
            assert_eq!(stats, only_the_flag);
            assert_eq!(
                (d.decoder.range, d.decoder.value),
                (r.decoder.range, r.decoder.value)
            );
        }
        seen[flag as usize] += 1;
    }
    assert!(seen.iter().all(|&n| n > 10), "{seen:?}");
}

/// #1083: `read_symbol` documents that a malformed CDF still decodes *something*, but a CDF with
/// entries above 32767 or out of order can make the chosen interval wider than 65535; the next
/// read's `r * (cdf >> 6)` then overflows (a panic in debug builds). The decoder never sees such a
/// CDF from a bitstream: defaults and `update_cdf` keep every entry in `0..32768` and in order.
#[test]
#[ignore = "#1083"]
fn read_symbol_survives_a_malformed_cdf() {
    let data = [235u8, 250, 194, 104, 82, 153, 149];
    let cdf = [61398u16, 22554, 42241, 0, 0];
    let mut d = ArithmeticDecoder::new(&data).unwrap();
    for _ in 0..100 {
        if d.read_symbol(&cdf).is_err() {
            break;
        }
    }
}

bitvue_test_alloc::install!();
