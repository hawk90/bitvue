//! Arithmetic Decoder
//!
//! Per AV1 Specification Section 8.2.2 (Arithmetic Decoding Process)
//!
//! Implements range-based arithmetic decoding for AV1 using the daala
//! entropy coder (multi-symbol arithmetic coding).
//!
//! ## Algorithm
//!
//! The decoder maintains state variables:
//! - `range`: Current coding range
//! - `value`: Current decoded value (EC window)
//! - `cnt`: Bit count for refill tracking
//!
//! For each symbol:
//! 1. Scale value by range
//! 2. Look up symbol in CDF
//! 3. Update range and value
//! 4. Renormalize if needed
//! 5. Update CDF for adaptation (if enabled)
//!
//! ## References
//!
//! Algorithm based on AV1 spec Section 8.2.2 and reference implementation.
//! CDF update logic implements adaptive probability per spec Section 8.3.

use bitvue_engine::{BitvueError, Result};

/// CDF scale constant (32768 = 2^15)
const CDF_SCALE: u32 = 32768;

/// Probability-value shift applied to each CDF entry before scaling by range.
/// Per AV1 spec Section 8.2.6 / rav1d `msac.rs` (`EC_PROB_SHIFT`).
const EC_PROB_SHIFT: u32 = 6;

/// Minimum probability floor (in 1/256ths of range) guaranteed to every remaining symbol,
/// so no symbol is ever assigned zero interval width regardless of its CDF value. Per AV1 spec
/// Section 8.2.6 / rav1d `msac.rs` (`EC_MIN_PROB`).
const EC_MIN_PROB: u32 = 4;

/// Window size in bits (matches rav1d: 64-bit on 64-bit systems)
/// Using usize which is 64-bit on modern systems
const EC_WIN_SIZE: usize = std::mem::size_of::<usize>() * 8;

/// Initial range value
const INITIAL_RANGE: u32 = 0x8000;

/// Arithmetic decoder invariants
/// Per AV1 spec and rav1d implementation:
/// - cnt must stay in range [-31, 16] (allows room for refill and renormalize)
/// - value must be in range [0, EC_WIN_SIZE)
/// - range must be in range [256, 65536] (2^8 to 2^16)
const MIN_CNT: i32 = -31;
const MAX_CNT: i32 = EC_WIN_SIZE as i32; // Maximum when fully refilled

/// Arithmetic decoder state
///
/// Implements daala entropy coder for AV1.
pub struct ArithmeticDecoder<'a> {
    /// Bitstream data
    data: &'a [u8],
    /// Current byte offset in bitstream
    offset: usize,
    /// Current bit offset within byte (0-7)
    #[allow(dead_code)]
    bit_offset: u8,
    /// Current coding range (rng in AV1 spec)
    pub range: u32,
    /// Current decoded value (dif in AV1 spec, EcWin in rav1d)
    pub value: usize,
    /// Bit counter for refill (-16..=0, indicating how many bits are valid)
    pub cnt: i32,
    /// Count of symbols read (for debugging)
    pub count: u64,
    /// Total renormalization shift so far, in bits. With `range` it gives [`Self::bit_position`].
    renorm_shift: u64,
    /// Enable CDF updates (adaptive probability)
    ///
    /// When true, CDF tables passed to `read_symbol_adaptive` are updated
    /// after each symbol decode, implementing the probability adaptation from
    /// AV1 spec Section 8.3. This is used for inter-frame coding where CDFs
    /// are updated incrementally as symbols are decoded.
    ///
    /// When false (e.g., for intra-only frames or when `disable_cdf_update` is
    /// signalled in the frame header), CDF tables remain fixed.
    pub allow_update_cdf: bool,
    /// Test-only: when `Some`, the decoder's `(range, cnt, value)` after every decoded symbol of
    /// a multi-symbol alphabet is appended, so a test can compare the sequence with a reference
    /// decoder's trace (one-symbol alphabets consume nothing and are not traced).
    #[cfg(test)]
    pub range_trace: Option<Vec<(u32, i32, usize)>>,
}

/// Update a CDF table after decoding symbol `s`, per AV1 spec Section 8.3 (`update_cdf`) --
/// transcribed from rav1d's `rav1d_msac_decode_symbol_adapt_rust`/`rav1d_msac_decode_bool_adapt_rust`
/// (`memorysafety/rav1d`, BSD-2-Clause, `src/msac.rs`), which implement the same generic formula
/// specialized for the multi-symbol and binary cases respectively.
///
/// CDF layout (real spec/rav1d convention, **not** the ascending one this decoder used before):
///
/// ```text
/// cdf = [d_0, d_1, ..., d_{N-2}, count]
///         ^              ^        ^
///         descending     always   adaptation
///         probability    0        count (0..=32)
/// ```
///
/// `d_i` is monotonically non-increasing with `d_{N-2} == 0`; see `SymbolDecoder`/`CdfContext`'s
/// docs for how this differs from the AV1 spec's raw default-CDF tables (context derivation is
/// still a later phase -- see `docs/DEVELOPMENT_PHASES.md` Phase 4's AV1 entropy-decoding note).
///
/// # Arguments
///
/// * `cdf` - Mutable CDF slice of length `n_symbols + 1`; last entry is the adaptation count.
/// * `symbol` - The decoded symbol index (0..n_symbols-1). Must be < cdf.len()-1.
pub fn update_cdf(cdf: &mut [u16], symbol: u8) {
    let n_symbols = cdf.len().saturating_sub(1);
    if n_symbols == 0 {
        return; // Defensive: nothing to update
    }

    let count = cdf[n_symbols];
    // Spec: 3 + (count > 15) + (count > 31) + min(FloorLog2(N), 2). That is 4 for N = 2 or 3 and
    // 5 for N >= 4, so the extra step applies from 4 symbols. (dav1d writes `n_symbols > 2`, but
    // its `n_symbols` is N - 1; here `n_symbols` is N.)
    let rate = 4 + (count >> 4) + u16::from(n_symbols > 3);
    let val = symbol as usize;

    for entry in &mut cdf[..val] {
        *entry += ((1u16 << 15) - *entry) >> rate;
    }
    for entry in &mut cdf[val..n_symbols] {
        *entry -= *entry >> rate;
    }

    cdf[n_symbols] = count + u16::from(count < 32);
}

impl<'a> ArithmeticDecoder<'a> {
    /// Create a new arithmetic decoder
    ///
    /// Initializes the decoder following rav1d/dav1d initialization.
    /// Per AV1 spec Section 8.2.1 (Initialization process for symbol decoder).
    pub fn new(data: &'a [u8]) -> Result<Self> {
        // Spec 8.2.2 (`init_symbol(sz)`) takes any size from one byte: a tile of skip blocks
        // fits in one. What the window cannot read is filled with ones, like dav1d's `ctx_refill`.
        if data.is_empty() {
            return Err(BitvueError::InvalidData(
                "Arithmetic decoder needs at least 1 byte".to_string(),
            ));
        }

        let mut decoder = Self {
            data,
            offset: 0,
            bit_offset: 0,
            range: INITIAL_RANGE,
            value: 0,
            cnt: -15, // Start with -15, will be updated by refill
            count: 0,
            renorm_shift: 0,
            allow_update_cdf: true, // Enable adaptive CDFs
            #[cfg(test)]
            range_trace: None,
        };

        // Call refill to load initial bytes (matching rav1d/dav1d)
        decoder.refill()?;

        tracing::debug!(
            "ArithmeticDecoder::new: EC_WIN_SIZE={}, value=0x{:016X}, range={}, cnt={}",
            EC_WIN_SIZE,
            decoder.value,
            decoder.range,
            decoder.cnt
        );

        Ok(decoder)
    }

    /// Read a symbol using a CDF table
    ///
    /// CDF is a cumulative distribution function where:
    /// - `cdf[0]` = 0
    /// - `cdf[i]` = cumulative probability up to symbol i (scaled to 0..32768)
    /// - `cdf[n]` = 32768 (total probability)
    /// - `cdf[n_symbols]` = count (for adaptive updates)
    ///
    /// Per AV1 spec Section 8.3 (Symbol Decoding Functions).
    ///
    /// `cdf` uses the real spec/rav1d descending convention (see `update_cdf`'s doc) -- entries
    /// `0..n_symbols-1` are a monotonically non-increasing probability curve ending in `0`, and
    /// entry `n_symbols` is the adaptation count (not consulted here; only `update_cdf`/
    /// `read_symbol_adaptive` touch it).
    ///
    /// Transcribed from rav1d's `rav1d_msac_decode_symbol_adapt_rust` (`memorysafety/rav1d`,
    /// BSD-2-Clause, `src/msac.rs`), including the `EC_MIN_PROB` probability floor that guarantees
    /// every remaining symbol at least a minimal interval width regardless of its CDF value (this
    /// is why a malformed/degenerate CDF still decodes *something* rather than looping forever or
    /// dividing by zero).
    ///
    /// Returns the symbol index (0..n_symbols-1)
    pub fn read_symbol(&mut self, cdf: &[u16]) -> Result<u8> {
        if cdf.len() < 2 {
            return Err(BitvueError::InvalidData(
                "CDF must have at least 2 entries".to_string(),
            ));
        }

        let n_symbols = (cdf.len() - 1) as u32;

        let c = (self.value >> (EC_WIN_SIZE - 16)) as u32;
        let r = self.range >> 8;

        let mut u;
        let mut v = self.range;
        let mut val: u32 = 0;
        loop {
            u = v;
            let cdf_val = cdf[val as usize] as u32;
            v = r * (cdf_val >> EC_PROB_SHIFT);
            v >>= 7 - EC_PROB_SHIFT;
            // Spec: EC_MIN_PROB * (N - symbol - 1). (dav1d's `n_symbols` is N - 1, so its
            // `n_symbols - val` is this; here `n_symbols` is N, hence the extra `- 1`.)
            v += EC_MIN_PROB * (n_symbols - 1 - val);
            if c >= v {
                break;
            }
            val += 1;
            if val >= n_symbols {
                // A well-formed CDF always has its last real entry (index n_symbols-1) equal to
                // 0, which guarantees termination before this point -- reaching here means the
                // CDF is malformed (last real entry non-zero) rather than a normal decode outcome.
                return Err(BitvueError::InvalidData(
                    "CDF decode overran symbol alphabet -- last real entry must be 0".to_string(),
                ));
            }
        }

        self.value = self.value.wrapping_sub((v as usize) << (EC_WIN_SIZE - 16));
        self.range = u - v;

        // Renormalize to keep range in valid bounds
        self.renormalize()?;

        self.count += 1;
        #[cfg(test)]
        if n_symbols > 1 {
            if let Some(trace) = &mut self.range_trace {
                trace.push((self.range, self.cnt, self.value));
            }
        }
        Ok(val as u8)
    }

    /// Read a symbol and update the CDF for adaptive probability estimation.
    ///
    /// This is the adaptive variant of `read_symbol`. In addition to decoding
    /// the symbol, it updates the CDF entries in-place via `update_cdf` (AV1 spec Section 8.3)
    /// when `allow_update_cdf` is enabled.
    ///
    /// When `allow_update_cdf` is false the CDF is not modified (same as
    /// calling `read_symbol` with the same CDF).
    pub fn read_symbol_adaptive(&mut self, cdf: &mut [u16]) -> Result<u8> {
        let symbol = self.read_symbol(cdf)?;

        if self.allow_update_cdf {
            update_cdf(cdf, symbol);
        }

        Ok(symbol)
    }

    /// Information consumed so far, in (fractional) bits, up to a constant offset: only
    /// differences between two positions are meaningful.
    ///
    /// Decoding a symbol narrows the interval from `r` to `r'`, which costs `log2(r / r')` bits.
    /// Renormalizing multiplies `range` by `2^d` and adds `d` to the shift total, so
    /// `renorm_shift - log2(range)` grows by exactly that cost for every symbol, whether or not it
    /// renormalized. A one-symbol alphabet leaves `range` unchanged and costs nothing.
    pub fn bit_position(&self) -> f64 {
        self.renorm_shift as f64 - (self.range as f64).log2()
    }

    /// Configure whether CDF updates are applied by `read_symbol_adaptive`.
    ///
    /// Set to `false` for frames that signal `disable_cdf_update = 1` in
    /// their frame header (AV1 spec Section 5.9.2).
    pub fn set_allow_update_cdf(&mut self, allow: bool) {
        self.allow_update_cdf = allow;
    }

    /// Read a boolean value with given probability
    ///
    /// Probability is scaled to 0..32768 where:
    /// - 0 = always false
    /// - 32768 = always true
    /// - 16384 = 50/50
    pub fn read_bool(&mut self, prob: u16) -> Result<bool> {
        // Descending-convention 2-symbol CDF equivalent to the old ascending [0, prob, 32768] --
        // see `update_cdf`'s doc for the convention. Symmetric at prob=16384 (the only value any
        // current caller uses, all in `SymbolDecoder::read_residual_block`'s literal-bit reads).
        let cdf = [CDF_SCALE as u16 - prob, 0u16, 0u16];
        let symbol = self.read_symbol(&cdf)?;
        Ok(symbol == 1)
    }

    /// Renormalize the decoder state, per AV1 spec Section 8.2.2 / rav1d's `ctx_norm`
    /// (`memorysafety/rav1d`, BSD-2-Clause, `src/msac.rs:324-335`).
    ///
    /// Uses count-leading-zeros to determine the shift amount efficiently: `d = clz(range) - 16`
    /// is algebraically identical to rav1d's `d = 15 ^ (31 ^ clz(rng))` for `range` in its
    /// post-decode valid range (`<= 65535`, i.e. `clz(range) >= 16`) -- both reduce to the same
    /// "bring the MSB of range to bit position 15" shift amount.
    ///
    /// The refill trigger is `(cnt_old as u32) < (d as u32)` -- an **unsigned** comparison, not
    /// `new_cnt < 0`. These agree whenever `cnt`/`d` are non-negative (the common case), but
    /// diverge once `cnt` has already gone negative (allowed, down to `MIN_CNT`): rav1d's
    /// comment calls this "avoids redundant refills at eob" -- once genuinely out of real data,
    /// re-triggering refill on every subsequent decode is both unnecessary (the exhausted-buffer
    /// branch already synthesizes 1-bits) and, prior to this fix, this decoder used a naive
    /// `new_cnt < 0` check that refilled on every such call instead.
    fn renormalize(&mut self) -> Result<()> {
        let d = (self.range.leading_zeros() as i32) - 16;

        debug_assert!(self.cnt >= MIN_CNT, "cnt below minimum before renormalize");

        if d > 0 {
            let cnt_old = self.cnt;

            if cnt_old - d < MIN_CNT {
                return Err(BitvueError::InvalidData(format!(
                    "Arithmetic decoder cnt underflow: {} - {} < {} (MIN_CNT)",
                    cnt_old, d, MIN_CNT
                )));
            }

            self.range <<= d;
            self.value <<= d;
            self.cnt = cnt_old - d;
            self.renorm_shift += d as u64;

            if (cnt_old as u32) < (d as u32) {
                self.refill()?;
            }
        }

        debug_assert!(self.cnt <= MAX_CNT, "cnt above maximum after renormalize");

        Ok(())
    }

    /// Refill the value window with bits from bitstream
    ///
    /// Following rav1d/dav1d refill logic.
    /// Reads bytes from bitstream and shifts them into value window.
    ///
    /// # Invariants
    ///
    /// - cnt must be in range [MIN_CNT, MAX_CNT] before calling
    /// - c calculation must not underflow (validated below)
    /// - value must stay in range [0, EC_WIN_SIZE]
    fn refill(&mut self) -> Result<()> {
        // Validate cnt invariant before refill
        debug_assert!(self.cnt >= MIN_CNT, "cnt below minimum before refill");

        // Calculate bit position to insert next byte
        // c = EC_WIN_SIZE - cnt - 24
        let mut c = (EC_WIN_SIZE as i32) - self.cnt - 24;

        // Validate c is non-negative (no underflow in calculation)
        // If cnt becomes very negative, this could underflow
        if c < 0 {
            return Err(BitvueError::InvalidData(format!(
                "Arithmetic decoder cnt underflow detected during refill: cnt={}, would require c={}",
                self.cnt, c
            )));
        }

        let mut value = self.value;

        loop {
            if self.offset >= self.data.len() {
                // Exhausted buffer: fill the low (c+8) bits with 1s. Per rav1d's `ctx_refill`,
                // this is `dif |= !(!(0xff) << c)` -- computed here as a direct bit-count fill
                // (`(1 << n) - 1`) instead, both to sidestep the shift-amount overflow this
                // decoder's own `EC_WIN_SIZE - MIN_CNT - 24` invariant permits (up to 71 on a
                // 64-bit build, past the 63-bit shift limit -- the original real crash this
                // branch exists for, see `coding_unit`'s module doc) and because the double-NOT
                // form `!(!(X << c))` is a no-op in Rust (bitwise NOT is its own inverse) and so
                // did not actually implement "fill remaining bits" at all before this fix -- it
                // silently set only 8 bits at a fixed offset instead of every low bit up to `c`.
                let fill_bits = (c + 8).clamp(0, EC_WIN_SIZE as i32) as u32;
                let fill_mask = if fill_bits >= EC_WIN_SIZE as u32 {
                    usize::MAX
                } else {
                    (1usize << fill_bits) - 1
                };
                value |= fill_mask;
                break;
            }

            // Read byte, inverted -- per rav1d's `dif |= ((buf[0] ^ 0xff) as EcWin) << c`. This
            // inversion is not cosmetic: it is how the spec's carryless range coder represents
            // the "difference from the top of the range" register: without it, `value` holds the
            // wrong half of the coding interval and every downstream threshold comparison in
            // `read_symbol` is wrong relative to what a real encoder produced, even though the
            // decode still "succeeds" (produces some in-range symbol) -- exactly the kind of
            // silent-not-crash-but-wrong-values gap this rewrite exists to close.
            let byte = self.data[self.offset];
            self.offset += 1;

            value |= ((byte ^ 0xFF) as usize) << c;
            c -= 8;

            if c < 0 {
                break;
            }
        }

        self.value = value;
        self.cnt = (EC_WIN_SIZE as i32) - c - 24;

        // Validate cnt invariant after refill
        debug_assert!(self.cnt <= MAX_CNT, "cnt above maximum after refill");

        Ok(())
    }

    /// Whether the data ends exactly where the symbols read so far say it should (the spec's
    /// `exit_symbol` padding rule, 8.2.4): the encoder's flush leaves a single `1` bit right after
    /// the last bit the decoder shifted out of its window, and only `0` bits after that up to the
    /// end of the tile.
    ///
    /// A decode that has gone off the rails -- a wrong context, a wrong CDF, a header that put
    /// the tile start in the wrong place -- usually stops somewhere else; this is the only check
    /// of a decode the bitstream itself offers. It is not a comparison with a reference decoder
    /// and does not prove the decode right: a wrong value that does not change which bits are
    /// read (a mis-ordered DRL candidate, say) still passes, and so can a fault confined to the
    /// last few symbols. On a tile of a few bytes even a wrong symbol read can pass, when it
    /// decodes to the same value with the same renormalisation (#866, #871: see
    /// `Provenance::Verified`). Call it after the last symbol of the tile.
    pub fn padding_is_conformant(&self) -> bool {
        // `8 * offset - (cnt + 16)` is the number of bits shifted out of the window; the
        // trailing bit sits one position further on.
        let trailing = 8 * self.offset as i64 - i64::from(self.cnt) - 15;
        let total = 8 * self.data.len() as i64;
        if trailing < 0 || trailing >= total {
            return false;
        }
        let (byte, bit) = (trailing as usize / 8, trailing as usize % 8);
        // Within the trailing byte: a 1 at `bit`, zeros below it.
        let below = self.data[byte] & (0xFFu32 >> (bit + 1)) as u8;
        self.data[byte] >> (7 - bit) & 1 == 1
            && below == 0
            && self.data[byte + 1..].iter().all(|&b| b == 0)
    }

    /// Get current byte offset
    #[allow(dead_code)]
    pub fn byte_offset(&self) -> usize {
        self.offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fair coin costs one bit per read, and a one-symbol alphabet costs nothing.
    #[test]
    fn bit_position_charges_one_bit_per_fair_bool() {
        let data: Vec<u8> = (0..64u32).map(|i| (i * 37 + 11) as u8).collect();
        let mut d = ArithmeticDecoder::new(&data).unwrap();
        let start = d.bit_position();
        for _ in 0..200 {
            d.read_bool(16384).unwrap();
        }
        let spent = d.bit_position() - start;
        assert!(
            (spent - 200.0).abs() < 2.0,
            "200 fair bools cost {spent} bits"
        );

        let before = d.bit_position();
        d.read_symbol(&[0, 0]).unwrap();
        assert_eq!(d.bit_position(), before, "a one-symbol alphabet is free");
    }

    /// An unlikely symbol costs more than a likely one: the cost follows `-log2(p)`.
    #[test]
    fn bit_position_charges_rare_symbols_more() {
        let data: Vec<u8> = (0..64u32).map(|i| (i * 37 + 11) as u8).collect();
        // P(symbol 0) = 1/16 with the descending CDF convention: cdf[0] = 32768 * (1 - 1/16).
        let cdf = [30720u16, 0, 0];
        let mut d = ArithmeticDecoder::new(&data).unwrap();
        let (mut rare, mut common) = (Vec::new(), Vec::new());
        for _ in 0..300 {
            let before = d.bit_position();
            let sym = d.read_symbol(&cdf).unwrap();
            let cost = d.bit_position() - before;
            if sym == 0 {
                rare.push(cost)
            } else {
                common.push(cost)
            }
        }
        let mean = |v: &Vec<f64>| v.iter().sum::<f64>() / v.len() as f64;
        assert!(!rare.is_empty() && !common.is_empty());
        assert!(
            mean(&rare) > 3.0 * mean(&common),
            "{} vs {}",
            mean(&rare),
            mean(&common)
        );
        assert!(rare.iter().chain(&common).all(|&c| c >= 0.0));
    }

    #[test]
    fn test_decoder_creation() {
        let data = vec![0x80, 0x00, 0x12, 0x34];
        let decoder = ArithmeticDecoder::new(&data);
        assert!(decoder.is_ok());

        let decoder = decoder.unwrap();
        eprintln!(
            "value = 0x{:08X}, range = 0x{:04X}, cnt = {}",
            decoder.value, decoder.range, decoder.cnt
        );
        assert_eq!(decoder.range, INITIAL_RANGE);
        // After refill with EC_WIN_SIZE=64, cnt starts at -15 so c=55. Each byte is XORed with
        // 0xFF before shifting in (per rav1d's ctx_refill -- see refill()'s doc):
        // (0x80^0xFF)<<55 = 0x7F<<55, (0x00^0xFF)<<47 = 0xFF<<47, (0x12^0xFF)<<39 = 0xED<<39,
        // (0x34^0xFF)<<31 = 0xCB<<31, then exhausted-buffer fill of the low (c=23)+8=31 bits.
        // Exact value cross-checked with a standalone Python trace of the same algorithm.
        // cnt = 64 - 23 - 24 = 17
        assert_eq!(decoder.value, 0x3FFF_F6E5_FFFF_FFFF_usize);
        assert_eq!(decoder.cnt, 17);
    }

    #[test]
    fn test_decoder_needs_at_least_one_byte() {
        assert!(ArithmeticDecoder::new(&[]).is_err());
    }

    /// A one-byte tile (a tile of skip blocks) is legal (spec 8.2.2 reads `min(8 * sz, 15)`
    /// bits): the decoder starts on it and reads symbols from the byte and the ones after it.
    #[test]
    fn test_one_byte_tile_decodes() {
        let data = [0x80u8];
        let mut decoder = ArithmeticDecoder::new(&data).unwrap();
        let mut cdf = vec![16384u16, 0, 0];
        for _ in 0..8 {
            decoder.read_symbol_adaptive(&mut cdf).unwrap();
        }
    }

    #[test]
    fn test_read_symbol_uniform() {
        // Uniform distribution: 4 symbols, each 25% probability, in the real spec/rav1d
        // descending convention (see `update_cdf`'s doc) -- equivalent to the old ascending
        // [0, 8192, 16384, 24576, 32768] via `d[i] = 32768 - ascending[i+1]`:
        //   d[0] = 32768-8192=24576, d[1]=32768-16384=16384, d[2]=32768-24576=8192, d[3]=0 (last
        //   real entry), d[4]=0 (adaptation count).
        let cdf = vec![24576u16, 16384, 8192, 0, 0];

        // After refill with EC_WIN_SIZE=64, each byte is XORed with 0xFF before shifting in (see
        // refill()'s doc) -- for this data the top 16 bits of value come out as c = 16383 (cross-
        // checked with a standalone Python trace of the same refill algorithm).
        let data = vec![0x80, 0x00, 0x00, 0x00];
        let mut decoder = ArithmeticDecoder::new(&data).unwrap();

        // Hand-worked trace (r = range>>8 = 32768>>8 = 128, c = 16383, EC_PROB_SHIFT=6,
        // EC_MIN_PROB=4):
        //   val=0: v = 128*(24576>>6)>>1 + 4*4 = 128*384>>1 + 16 = 24576+16 = 24592; c<v, continue
        //   val=1: v = 128*(16384>>6)>>1 + 4*3 = 128*256>>1 + 12 = 16384+12 = 16396; c<v, continue
        //   val=2: v = 128*(8192>>6)>>1  + 4*2 = 128*128>>1  + 8  = 8192+8   = 8200;  c>=v, accept
        let symbol = decoder.read_symbol(&cdf);
        assert!(symbol.is_ok());
        assert_eq!(symbol.unwrap(), 2);
    }

    /// Pseudo-random bytes whose first bit is 0, like every encoder's output.
    fn noise(seed: u32, len: usize) -> Vec<u8> {
        let mut v: Vec<u8> = (0..len as u32)
            .map(|i| {
                (i.wrapping_mul(2_654_435_761) ^ seed.wrapping_mul(40_503)).rotate_left(i % 29)
                    as u8
            })
            .collect();
        v[0] &= 0x7f;
        v
    }

    /// `read_bool(prob)` is the binary `read_symbol` over `[32768 - prob, 0, 0]`, returning
    /// whether symbol 1 came up: the same value and the same decoder state afterwards.
    #[test]
    fn read_bool_is_a_binary_symbol_read_over_the_inverted_probability() {
        for seed in 0..50 {
            let data = noise(seed, 64);
            let mut a = ArithmeticDecoder::new(&data).unwrap();
            let mut b = ArithmeticDecoder::new(&data).unwrap();
            for (i, prob) in [1u16, 100, 4096, 16384, 30000, 32767]
                .iter()
                .cycle()
                .take(120)
                .enumerate()
            {
                let got = a.read_bool(*prob).unwrap();
                let want = b.read_symbol(&[32768 - prob, 0, 0]).unwrap() == 1;
                assert_eq!(got, want, "seed {seed} read {i} prob {prob}");
                assert_eq!((a.range, a.value, a.cnt), (b.range, b.value, b.cnt));
            }
        }
    }

    /// `prob` is the probability of `false`: a bool read with `prob` comes up `true` about
    /// `1 - prob / 32768` of the time.
    #[test]
    fn read_bool_prob_is_the_probability_of_false() {
        for (prob, want_true) in [(4096u16, 0.875), (16384, 0.5), (28672, 0.125)] {
            let (mut trues, mut total) = (0u32, 0u32);
            for seed in 0..40 {
                let data = noise(seed, 256);
                let mut d = ArithmeticDecoder::new(&data).unwrap();
                for _ in 0..1000 {
                    trues += u32::from(d.read_bool(prob).unwrap());
                    total += 1;
                }
            }
            let got = f64::from(trues) / f64::from(total);
            assert!((got - want_true).abs() < 0.03, "prob {prob}: true {got}");
        }
    }

    /// A well-formed CDF (descending, last real entry 0) never errors, whatever the data, and
    /// every symbol of it can come up -- the last one included.
    #[test]
    fn a_well_formed_cdf_never_errors_and_reaches_every_symbol() {
        let cdf = [24576u16, 16384, 8192, 0, 0];
        let mut seen = [false; 4];
        for seed in 0..40 {
            let data = noise(seed, 32);
            let mut d = ArithmeticDecoder::new(&data).unwrap();
            for _ in 0..100 {
                seen[usize::from(d.read_symbol(&cdf).unwrap())] = true;
            }
        }
        assert_eq!(seen, [true; 4]);
    }

    /// A CDF slice without symbols (one entry or none) is left alone rather than indexed.
    #[test]
    fn update_cdf_leaves_a_cdf_without_symbols_alone() {
        let mut one = [7u16];
        update_cdf(&mut one, 0);
        assert_eq!(one, [7]);
        let mut none: [u16; 0] = [];
        update_cdf(&mut none, 0);
    }

    #[test]
    fn test_read_symbol_errors_instead_of_panicking_on_alphabet_overrun() {
        // A malformed CDF -- its last real entry is non-zero, so the decode loop has no
        // guaranteed terminating symbol. Every byte XORs to 0x00 during refill (0xFF ^ 0xFF), so
        // the decoder's top 16 bits (c) are 0, smaller than the non-zero floor at every step and
        // forcing the loop past the end. Verifies read_symbol returns a real error instead of
        // panicking/indexing out of bounds. (A *well-formed* CDF with c == 0 is not an error: it
        // selects the last symbol; see `decoder_reads_back_what_a_libaom_style_encoder_wrote`.)
        let cdf = vec![24576u16, 16384, 8192, 5000, 0];
        let data = vec![0xFF; 8];
        let mut decoder = ArithmeticDecoder::new(&data).unwrap();

        let result = decoder.read_symbol(&cdf);
        assert!(
            result.is_err(),
            "Should error rather than panic when the decode loop would overrun the alphabet"
        );
        match result {
            Err(BitvueError::InvalidData(message)) => {
                assert!(
                    message.contains("overran"),
                    "Error should describe the overrun: {message}"
                );
            }
            _ => panic!("Expected InvalidData error"),
        }
    }

    #[test]
    fn test_cdf_validation_too_short() {
        // CDF with only 1 entry (minimum is 2)
        let cdf = vec![0u16];
        let data = vec![0x80, 0x00, 0x00, 0x00];
        let mut decoder = ArithmeticDecoder::new(&data).unwrap();

        let result = decoder.read_symbol(&cdf);
        assert!(result.is_err(), "Should reject CDF that's too short");
    }

    #[test]
    fn test_allow_update_cdf_field_accessible() {
        // Verify that allow_update_cdf is a public field, not dead code
        let data = vec![0x80, 0x00, 0x00, 0x00];
        let mut decoder = ArithmeticDecoder::new(&data).unwrap();

        // Default should be true (adaptive CDFs enabled)
        assert!(decoder.allow_update_cdf);

        // Can be disabled via set_allow_update_cdf
        decoder.set_allow_update_cdf(false);
        assert!(!decoder.allow_update_cdf);

        // Can be re-enabled
        decoder.set_allow_update_cdf(true);
        assert!(decoder.allow_update_cdf);
    }

    #[test]
    fn test_update_cdf_shifts_probability() {
        // Descending-convention uniform 2-symbol CDF: [16384, 0, 0] (see `update_cdf`'s doc).
        // Decoding symbol 0 should DECREASE cdf[0] -- a smaller descending threshold means a
        // wider interval (higher probability) for symbol 0 on the next decode.
        //
        // Hand-worked: n_symbols=2, count=cdf[2]=0, rate=4+(0>>4)+(2>2?1:0)=4.
        // val=0 -> entries[..0] empty (nothing pushed up); entries[0..2] pushed down:
        //   cdf[0] -= cdf[0]>>4 = 16384 - 1024 = 15360
        //   cdf[1] -= cdf[1]>>4 = 0 - 0 = 0
        // cdf[2] (count) = 0 + 1 = 1
        let mut cdf = vec![16384u16, 0u16, 0u16];

        update_cdf(&mut cdf, 0);

        assert_eq!(cdf, vec![15360, 0, 1]);
    }

    #[test]
    fn test_update_cdf_shifts_probability_other_symbol() {
        // Same starting CDF, but decoding symbol 1 this time: entries[..1] = [cdf[0]] pushed UP
        // toward 32768 instead (symbol 0 becomes *less* likely, symbol 1 more likely).
        //   cdf[0] += (32768-16384)>>4 = 16384 + 1024 = 17408
        //   cdf[1] -= cdf[1]>>4 = 0 - 0 = 0   (still in entries[val..n_symbols] = entries[1..2])
        let mut cdf = vec![16384u16, 0u16, 0u16];

        update_cdf(&mut cdf, 1);

        assert_eq!(cdf, vec![17408, 0, 1]);
    }

    #[test]
    fn test_update_cdf_no_op_when_disabled() {
        // When allow_update_cdf is false, read_symbol_adaptive should not modify the CDF
        let data = vec![0x80, 0x00, 0x00, 0x00];
        let mut decoder = ArithmeticDecoder::new(&data).unwrap();
        decoder.set_allow_update_cdf(false);

        let mut cdf = vec![16384u16, 0u16, 0u16];
        let original = cdf.clone();

        let result = decoder.read_symbol_adaptive(&mut cdf);
        assert!(result.is_ok());

        // CDF should be unchanged since allow_update_cdf is false
        assert_eq!(
            cdf, original,
            "CDF should not be modified when allow_update_cdf is false"
        );
    }

    #[test]
    fn test_update_cdf_applied_when_enabled() {
        // When allow_update_cdf is true, read_symbol_adaptive should modify the CDF
        let data = vec![0x80, 0x00, 0x00, 0x00];
        let mut decoder = ArithmeticDecoder::new(&data).unwrap();
        // allow_update_cdf defaults to true

        let mut cdf = vec![16384u16, 0u16, 0u16];
        let original = cdf.clone();

        let result = decoder.read_symbol_adaptive(&mut cdf);
        assert!(result.is_ok());

        // CDF should have changed since allow_update_cdf is true
        assert_ne!(
            cdf, original,
            "CDF should be modified when allow_update_cdf is true"
        );
        // The count slot must have incremented, and the last real entry stays 0.
        assert_eq!(cdf[1], 0, "last real entry must stay 0");
        assert_eq!(cdf[2], 1, "adaptation count should increment from 0 to 1");
    }
}

/// Independent oracles for the symbol decoder, written from the AV1 spec (8.2.6 symbol decoding,
/// 8.3.? CDF adaptation) and libaom's `od_ec_enc` range encoder -- not from the decoder code under
/// test, so a convention slip in `read_symbol`/`update_cdf` (the two `N` vs `N - 1` offsets) shows
/// up here instead of passing a self-consistent round trip.
#[cfg(test)]
mod spec_oracle_tests {
    use super::*;

    /// xorshift64*.
    struct Rng(u64);
    impl Rng {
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

    /// A well-formed CDF in this crate's layout: `n` descending entries ending in 0, then the
    /// adaptation count.
    fn random_cdf(rng: &mut Rng, n: usize) -> Vec<u16> {
        let mut v: Vec<u16> = (0..n - 1).map(|_| 1 + rng.below(32766) as u16).collect();
        v.sort_unstable_by(|a, b| b.cmp(a));
        v.push(0);
        v.push(0);
        v
    }

    /// Spec 8.3 CDF adaptation, applied to the spec's own *cumulative* representation
    /// (`cdf[i] = 32768 * P(symbol <= i)`, ascending); `icdf` is converted in and back out.
    fn spec_update(icdf: &mut [u16], symbol: usize) {
        let n = icdf.len() - 1;
        let count = icdf[n];
        let rate = 3
            + u32::from(count > 15)
            + u32::from(count > 31)
            + (usize::BITS - 1 - n.leading_zeros()).min(2);
        let mut cdf: Vec<u32> = icdf[..n - 1]
            .iter()
            .map(|&v| 32768 - u32::from(v))
            .collect();
        let mut tmp = 0u32;
        for (i, c) in cdf.iter_mut().enumerate() {
            if i == symbol {
                tmp = 32768;
            }
            if tmp < *c {
                *c -= (*c - tmp) >> rate;
            } else {
                *c += (tmp - *c) >> rate;
            }
        }
        for (i, c) in cdf.iter().enumerate() {
            icdf[i] = (32768 - c) as u16;
        }
        icdf[n] = count + u16::from(count < 32);
    }

    #[test]
    fn update_cdf_matches_the_spec_adaptation_rate_for_every_alphabet_size() {
        let mut rng = Rng(0x1234_5678_9abc_def1);
        for n in 2..=16usize {
            for count in 0..=33u16 {
                for _ in 0..20 {
                    let mut ours = random_cdf(&mut rng, n);
                    ours[n] = count.min(32);
                    let mut spec = ours.clone();
                    let symbol = rng.below(n as u64) as usize;
                    update_cdf(&mut ours, symbol as u8);
                    spec_update(&mut spec, symbol);
                    assert_eq!(ours, spec, "n={n} count={count} symbol={symbol}");
                }
            }
        }
    }

    /// libaom's `od_ec_enc` (entenc.c), transcribed: the encoder side of the same range coder.
    struct Encoder {
        low: u64,
        rng: u32,
        cnt: i32,
        precarry: Vec<u16>,
    }

    impl Encoder {
        fn new() -> Self {
            Self {
                low: 0,
                rng: 0x8000,
                cnt: -9,
                precarry: Vec::new(),
            }
        }

        fn normalize(&mut self, mut low: u64, rng: u32) {
            let d = 16 - (32 - rng.leading_zeros() as i32);
            let mut c = self.cnt;
            let mut s = c + d;
            if s >= 0 {
                c += 16;
                let mut m = (1u64 << c) - 1;
                if s >= 8 {
                    self.precarry.push((low >> c) as u16);
                    low &= m;
                    c -= 8;
                    m >>= 8;
                }
                self.precarry.push((low >> c) as u16);
                s = c + d - 24;
                low &= m;
            }
            self.low = low << d;
            self.rng = rng << d;
            self.cnt = s;
        }

        /// `icdf` is this crate's descending layout (`32768 - cdf`), i.e. libaom's `icdf`.
        fn encode(&mut self, symbol: usize, icdf: &[u16]) {
            let n = icdf.len() - 2; // libaom's `N = nsyms - 1`
            let (mut low, mut rng) = (self.low, self.rng);
            let fh = u32::from(icdf[symbol]);
            let term = |f: u32, k: usize| (((rng >> 8) * (f >> 6)) >> 1) + 4 * (n - k) as u32;
            if symbol > 0 {
                let fl = u32::from(icdf[symbol - 1]);
                let u = term(fl, symbol - 1);
                let v = term(fh, symbol);
                low += u64::from(rng - u);
                rng = u - v;
            } else {
                rng -= term(fh, 0);
            }
            self.normalize(low, rng);
        }

        fn finish(mut self) -> Vec<u8> {
            let mut c = self.cnt;
            let mut s = 10 + c;
            let m = 0x3FFFu64;
            let mut e = ((self.low + m) & !m) | (m + 1);
            if s > 0 {
                let mut n = (1u64 << (c + 16)) - 1;
                loop {
                    self.precarry.push((e >> (c + 16)) as u16);
                    e &= n;
                    s -= 8;
                    c -= 8;
                    n >>= 8;
                    if s <= 0 {
                        break;
                    }
                }
            }
            let mut out = vec![0u8; self.precarry.len()];
            let mut carry = 0u32;
            for i in (0..self.precarry.len()).rev() {
                carry += u32::from(self.precarry[i]);
                out[i] = carry as u8;
                carry >>= 8;
            }
            out
        }
    }

    /// Encodes random symbols (mixed alphabet sizes, per-context CDFs adapting by the spec
    /// formula) and checks `ArithmeticDecoder` reads every one back.
    #[test]
    fn decoder_reads_back_what_a_libaom_style_encoder_wrote() {
        for seed in 1..=40u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let sizes = [2usize, 2, 3, 4, 5, 8, 13, 16];
            let contexts: Vec<Vec<u16>> = sizes.iter().map(|&n| random_cdf(&mut rng, n)).collect();

            let mut enc_cdfs = contexts.clone();
            let mut enc = Encoder::new();
            let mut script = Vec::new();
            for _ in 0..1500 {
                let ctx = rng.below(sizes.len() as u64) as usize;
                // Skewed towards low symbols so adaptation actually moves the CDFs.
                let sym = (rng.below(sizes[ctx] as u64) * rng.below(sizes[ctx] as u64)
                    / sizes[ctx] as u64) as usize;
                enc.encode(sym, &enc_cdfs[ctx]);
                spec_update(&mut enc_cdfs[ctx], sym);
                script.push((ctx, sym));
            }
            let bytes = enc.finish();

            let mut dec = ArithmeticDecoder::new(&bytes).unwrap();
            let mut dec_cdfs = contexts.clone();
            for (i, &(ctx, sym)) in script.iter().enumerate() {
                let got = dec.read_symbol_adaptive(&mut dec_cdfs[ctx]).unwrap();
                assert_eq!(
                    usize::from(got),
                    sym,
                    "seed {seed}, symbol #{i} (ctx {ctx})"
                );
            }
        }
    }

    /// The encoder's flush leaves exactly the padding the check looks for, so a decode that read
    /// every symbol passes -- and one that stopped early or read too much does not.
    #[test]
    fn padding_is_conformant_only_after_exactly_the_symbols_that_were_written() {
        for seed in 1..=40u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let cdf0 = random_cdf(&mut rng, 5);
            let mut enc_cdf = cdf0.clone();
            let mut enc = Encoder::new();
            let symbols: Vec<usize> = (0..400).map(|_| rng.below(5) as usize).collect();
            for &s in &symbols {
                enc.encode(s, &enc_cdf);
                spec_update(&mut enc_cdf, s);
            }
            let bytes = enc.finish();

            let mut cdf = cdf0.clone();
            let mut dec = ArithmeticDecoder::new(&bytes).unwrap();
            for (i, &s) in symbols.iter().enumerate() {
                if i + 1 < symbols.len() {
                    // Stopping early (a block's worth of symbols missing) must not pass.
                    assert!(
                        !dec.padding_is_conformant() || i + 8 >= symbols.len(),
                        "seed {seed}: passed after {i} of {} symbols",
                        symbols.len()
                    );
                }
                assert_eq!(usize::from(dec.read_symbol_adaptive(&mut cdf).unwrap()), s);
            }
            assert!(dec.padding_is_conformant(), "seed {seed}: exact decode");
        }
    }

    /// How often a corrupted stream still passes. After a flip the decoder reads different
    /// symbols, and the total number of bits it consumes ends up within a few `sqrt(n)` of the
    /// original by chance, so it lands exactly on the padding about once in that many tries: a
    /// few percent for a stream of a few hundred symbols, well under a percent for a frame-sized
    /// one. The check is strong evidence, not proof, and weaker for short tiles.
    #[test]
    fn padding_is_rarely_conformant_for_corrupted_or_truncated_data() {
        for (n_symbols, max_pass_per_mille) in [(600usize, 40usize), (20_000, 5)] {
            let mut rng = Rng(0xfeed_beef_1234_5678 ^ n_symbols as u64);
            let mut cdf0 = random_cdf(&mut rng, 4);
            cdf0[4] = 0;
            let mut enc_cdf = cdf0.clone();
            let mut enc = Encoder::new();
            let symbols: Vec<usize> = (0..n_symbols).map(|_| rng.below(4) as usize).collect();
            for &s in &symbols {
                enc.encode(s, &enc_cdf);
                spec_update(&mut enc_cdf, s);
            }
            let bytes = enc.finish();
            let decode = |data: &[u8]| {
                let mut cdf = cdf0.clone();
                let mut dec = ArithmeticDecoder::new(data).unwrap();
                for _ in 0..symbols.len() {
                    if dec.read_symbol_adaptive(&mut cdf).is_err() {
                        return false;
                    }
                }
                dec.padding_is_conformant()
            };
            assert!(decode(&bytes), "untouched stream of {n_symbols} symbols");

            // Bits in the stream body: a flip in the last few bytes can change only the final
            // symbols and so can pass more easily.
            let body = bytes.len() * 8 * 9 / 10;
            let step = (body / 1500).max(1);
            let (mut tried, mut passes) = (0, 0);
            for bit in (0..body).step_by(step) {
                let mut bad = bytes.clone();
                bad[bit / 8] ^= 0x80 >> (bit % 8);
                tried += 1;
                passes += usize::from(decode(&bad));
            }
            assert!(
                passes * 1000 <= tried * max_pass_per_mille,
                "{n_symbols} symbols: {passes} of {tried} bit flips still pass"
            );
            for cut in 1..=8 {
                assert!(!decode(&bytes[..bytes.len() - cut]), "truncated by {cut}");
            }
        }
    }
}
