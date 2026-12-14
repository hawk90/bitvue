//! What operating point 0 of the sequence header gives the model (spec E.3): its mode and
//! parameters, and the presentation times of the shown frames (E.4.7).

use super::smoothing::SmoothingParams;
use super::{FrameRecord, Mode, Unavailable};
use crate::sequence::{buffer_limits, max_decode_rate, SequenceHeader};
use bitvue_engine::FrameType;

/// `BUFFER_POOL_MAX_SIZE - 1 + 1`: with no `initial_display_delay_minus_1` the decoder waits until
/// the pool is full (spec 5.5.2: it defaults to `BUFFER_POOL_MAX_SIZE - 1`).
const DEFAULT_INITIAL_DISPLAY_DELAY: usize = 10;
/// The decoder model parameters of a stream with `timing_info` that is at an equal picture
/// interval but has no `decoder_model_info` (spec E.3.1).
const RESOURCE_MODE_ENCODER_BUFFER_DELAY: u32 = 20_000;
const RESOURCE_MODE_DECODER_BUFFER_DELAY: u32 = 70_000;

/// The mode and parameters operating point 0 gives the model.
pub(super) struct Setup {
    pub(super) mode: Mode,
    pub(super) smoothing: SmoothingParams,
    pub(super) bit_rate: u64,
    pub(super) buffer_size: u64,
    pub(super) max_decode_rate: f64,
    pub(super) initial_display_delay: usize,
}

/// The mode operating point 0 runs the model in and its parameters; `Err` when it has none.
pub(super) fn setup_of(seq: &SequenceHeader) -> Result<Setup, Unavailable> {
    let (Some(op), Some(timing)) = (seq.operating_points.first(), seq.timing_info.as_ref()) else {
        return Err(Unavailable::NoTimingModel);
    };
    if timing.time_scale == 0 || timing.num_units_in_display_tick == 0 {
        return Err(Unavailable::BadTicks);
    }
    let (mode, encoder_buffer_delay, decoder_buffer_delay, low_delay, dec_ct) =
        match (&seq.decoder_model_info, op.operating_parameters) {
            (Some(info), Some(params)) => {
                if info.num_units_in_decoding_tick == 0 {
                    return Err(Unavailable::BadTicks);
                }
                (
                    Mode::DecodingSchedule,
                    params.encoder_buffer_delay,
                    params.decoder_buffer_delay,
                    params.low_delay_mode,
                    Some(f64::from(info.num_units_in_decoding_tick) / f64::from(timing.time_scale)),
                )
            }
            (None, _) if timing.equal_picture_interval => (
                Mode::ResourceAvailability,
                RESOURCE_MODE_ENCODER_BUFFER_DELAY,
                RESOURCE_MODE_DECODER_BUFFER_DELAY,
                false,
                None,
            ),
            _ => return Err(Unavailable::NoTimingModel),
        };
    let limits = buffer_limits(seq.profile, op.seq_level_idx, op.seq_tier)
        .ok_or(Unavailable::NoLevelLimits)?;
    let max_decode_rate = max_decode_rate(op.seq_level_idx).ok_or(Unavailable::NoLevelLimits)?;
    Ok(Setup {
        mode,
        smoothing: SmoothingParams {
            bit_rate: limits.bit_rate_bps as f64,
            encoder_buffer_delay,
            decoder_buffer_delay,
            low_delay,
            dec_ct,
        },
        bit_rate: limits.bit_rate_bps,
        buffer_size: limits.buffer_size_bits,
        max_decode_rate: max_decode_rate as f64,
        initial_display_delay: op
            .initial_display_delay
            .map_or(DEFAULT_INITIAL_DISPLAY_DELAY, usize::from),
    })
}

/// `PresentationTime[ j ] - InitialPresentationDelay` for every shown frame (spec E.4.7), seconds.
/// `None` when a frame has no `frame_presentation_time` and the interval is not equal.
///
/// With an equal picture interval frame `j` is `j * num_ticks_per_picture * DispCT` late. Otherwise
/// it is `frame_presentation_time * DispCT` after the latest shown key frame before it (the first
/// frame is at 0); the value is the remainder of a counter modulo `1 << length`, lifted to the
/// smallest value that keeps the presentation times from running backwards.
pub(super) fn presentation_offsets(
    seq: &SequenceHeader,
    records: &[FrameRecord],
) -> Option<Vec<f64>> {
    let timing = seq.timing_info.as_ref()?;
    let disp_ct = f64::from(timing.num_units_in_display_tick) / f64::from(timing.time_scale);
    let shown = records
        .iter()
        .filter(|r| r.show_frame || r.show_existing_frame);
    if timing.equal_picture_interval {
        let step = f64::from(timing.num_ticks_per_picture?) * disp_ct;
        return Some(shown.enumerate().map(|(j, _)| j as f64 * step).collect());
    }
    let modulus = 1u64
        << (seq
            .decoder_model_info
            .as_ref()?
            .frame_presentation_time_length_minus_1
            + 1);
    let mut offsets: Vec<f64> = Vec::new();
    let mut last_key = 0.0;
    for (j, record) in shown.enumerate() {
        let offset = if j == 0 {
            0.0
        } else {
            let previous: f64 = offsets[j - 1];
            let min_ticks = ((previous - last_key) / disp_ct - 1e-9).ceil().max(0.0) as u64;
            let mut ticks = record.frame_presentation_time?;
            if ticks < min_ticks {
                ticks += (min_ticks - ticks).div_ceil(modulus) * modulus;
            }
            last_key + ticks as f64 * disp_ct
        };
        offsets.push(offset);
        if !record.show_existing_frame && record.frame_type == FrameType::Key {
            last_key = offset;
        }
    }
    Some(offsets)
}
