//! Where the stream breaks the conformance requirements (spec E.6) and the decode process (E.5):
//! the smoothing buffer requirements, and the decode process failures placed at their DFG.

use super::setup::Setup;
use super::smoothing::DfgTimes;
use super::{FrameRecord, Mode, OccupancyPoint, Violation, ViolationKind, EPSILON};
use bitvue_engine::FrameType;

/// The decode process's failures at their DFG and packet: a failure at a decoded frame is at its
/// DFG; one at a `show_existing_frame` has none.
pub(super) fn located<'a>(
    records: &'a [FrameRecord],
    found: Vec<(ViolationKind, usize)>,
) -> impl Iterator<Item = Violation> + 'a {
    let dfg_of = |index: usize| {
        (!records[index].show_existing_frame).then(|| {
            records[..index]
                .iter()
                .filter(|r| !r.show_existing_frame)
                .count()
        })
    };
    found.into_iter().map(move |(kind, index)| Violation {
        kind,
        dfg: dfg_of(index),
        packet: Some(records[index].packet),
    })
}

/// E.6: underflow, overflow and the two `decoder_buffer_delay` requirements.
pub(super) fn smoothing_violations(
    setup: &Setup,
    dfgs: &[&FrameRecord],
    times: &[DfgTimes],
    curve: &[OccupancyPoint],
) -> Vec<Violation> {
    let params = &setup.smoothing;
    let at = |dfg: usize, kind| Violation {
        kind,
        dfg: Some(dfg),
        packet: Some(dfgs[dfg].packet),
    };
    let mut violations = Vec::new();
    for (dfg, t) in times.iter().enumerate() {
        // ScheduledRemoval[ i ] < LastBitArrival[ i ]
        if !params.low_delay && t.scheduled_removal < t.last_bit_arrival - EPSILON {
            violations.push(at(dfg, ViolationKind::SmoothingBufferUnderflow));
        }
    }
    let mut overflowed = std::collections::BTreeSet::new();
    for point in curve {
        if point.bits > setup.buffer_size as f64 + 1e-6 {
            overflowed.insert(point.dfg);
        }
    }
    violations.extend(
        overflowed
            .into_iter()
            .map(|dfg| at(dfg, ViolationKind::SmoothingBufferOverflow)),
    );
    if setup.mode == Mode::DecodingSchedule {
        let delay = f64::from(params.decoder_buffer_delay);
        for dfg in 1..times.len() {
            if dfgs[dfg].frame_type == FrameType::Key {
                // TimeDelta[ i ] = ( ScheduledRemoval[ i ] - LastBitArrival[ i - 1 ] ) * 90 000
                let time_delta =
                    (times[dfg].scheduled_removal - times[dfg - 1].last_bit_arrival) * 90_000.0;
                if delay > (time_delta - 1e-6).ceil() {
                    violations.push(at(dfg, ViolationKind::DecoderBufferDelayConsistency));
                }
            }
        }
        let longest = 90_000.0 * setup.buffer_size as f64 / setup.bit_rate as f64;
        if params.decoder_buffer_delay == 0 || delay > longest {
            violations.push(Violation {
                kind: ViolationKind::DecoderBufferDelayLevel,
                dfg: None,
                packet: None,
            });
        }
    }
    violations
}
