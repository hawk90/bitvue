//! `ArithmeticDecoder::range_trace`: in test builds, the decoder's `(range, cnt, value)` after
//! every decoded symbol of a multi-symbol alphabet, when a test asks for it by setting the field to
//! `Some`, so the sequence can be compared with a reference decoder's trace (one-symbol alphabets
//! consume nothing and are not traced). Outside test builds the field is an empty placeholder and
//! recording compiles to nothing.

/// The decoder state after one symbol: `(range, cnt, value)`.
pub type RangeState = (u32, i32, usize);

/// Empty outside test builds.
#[cfg(not(test))]
#[derive(Debug, Default, Clone, Copy)]
pub struct RangeTrace;

#[cfg(not(test))]
pub(super) const OFF: RangeTrace = RangeTrace;

#[cfg(not(test))]
#[inline(always)]
pub(super) fn record(_trace: &mut RangeTrace, _n_symbols: u32, _state: RangeState) {}

/// The states recorded so far, or `None` when not tracing.
#[cfg(test)]
pub type RangeTrace = Option<Vec<RangeState>>;

#[cfg(test)]
pub(super) const OFF: RangeTrace = None;

#[cfg(test)]
pub(super) fn record(trace: &mut RangeTrace, n_symbols: u32, state: RangeState) {
    if n_symbols > 1 {
        if let Some(trace) = trace {
            trace.push(state);
        }
    }
}
