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

mod trace;
pub use trace::{RangeState, RangeTrace};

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
    /// Test builds: the state after every symbol while `Some` (see [`RangeTrace`]).
    pub range_trace: RangeTrace,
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
            range_trace: trace::OFF,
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

    /// Read a symbol using a CDF table (spec 8.2.6).
    ///
    /// `cdf` uses the real spec/rav1d descending convention (see `update_cdf`'s doc) -- entries
    /// `0..n_symbols-1` are a monotonically non-increasing probability curve ending in `0`, and
    /// entry `n_symbols` is the adaptation count (not consulted here; only `update_cdf`/
    /// `read_symbol_adaptive` touch it).
    ///
    /// Transcribed from rav1d's `rav1d_msac_decode_symbol_adapt_rust` (`memorysafety/rav1d`,
    /// BSD-2-Clause, `src/msac.rs`), including the `EC_MIN_PROB` probability floor that guarantees
    /// every remaining symbol at least a minimal interval width regardless of its CDF value. A CDF
    /// whose last real entry is not 0 is an error; one with entries above 32767 or out of order is
    /// not checked and can overflow `range` (#1083).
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
        trace::record(
            &mut self.range_trace,
            n_symbols,
            (self.range, self.cnt, self.value),
        );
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

    /// Read a boolean value. `prob` is the probability (Q15, `1..=32767`) of `false`: the read is
    /// the binary symbol over the CDF `[32768 - prob, 0, 0]`, `true` being symbol 1. 16384 is the
    /// spec's equiprobable `read_bool()` (8.2.3), the only value callers use. `prob = 0` makes the
    /// first CDF entry 32768, outside the valid range (#1083).
    pub fn read_bool(&mut self, prob: u16) -> Result<bool> {
        // Descending-convention 2-symbol CDF -- see `update_cdf`'s doc for the convention.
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
mod tests;

#[cfg(test)]
mod spec_oracle_tests;
