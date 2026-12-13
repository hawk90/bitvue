//! Metadata-indexing pipeline for `bitvue_engine::Core`.
//!
//! Populates `StreamState.container`/`.units` from a real file -- no pixel decode. This is
//! deliberately the *first* stage only (see docs/DEVELOPMENT_PHASES.md's decode-pipeline design
//! discussion, 2026-08-08), and only IVF/AV1 is supported so far. Other formats/codecs get an
//! honest `Event::DiagnosticAdded`, not a fabricated result.
//!
//! `.syntax` IS populated, but lazily: [`get_frame_syntax`] parses one unit's syntax tree on
//! demand (mirrors `Core::handle_command`'s `SelectBitRange`, which already does an on-demand
//! nearest-node lookup against whatever `.syntax` happens to hold) rather than eagerly building a
//! tree for every unit in [`index_stream`] -- that would be wasted work for units the UI never
//! looks at, and real cost on long streams.
//!
//! [`get_timeline`] builds a real `bitvue_engine::timeline::TimelineBase` from already-indexed
//! units via the existing (previously never-called) `frame_identity::TimelineMapper` -- see that
//! function's doc for why `StreamState.timeline: Option<TimelineModel>` is deliberately NOT
//! written to (that field's type is confirmed dead/vestigial code, not the real timeline design).
//!
//! # Why this crate exists, and why it's not inside `bitvue-engine`
//!
//! `bitvue-engine` is a leaf crate (nothing in it depends on codec/format crates) -- `Core` can't
//! call into `bitvue-av1-codec` directly. But `Core::get_stream()`/`get_job_manager()` are already
//! public, so a crate on the *other* side of that dependency edge (this one, which depends on
//! `bitvue-engine` the same way `bitvue-decode` does) can read/write `StreamState` through the
//! existing `Arc<RwLock<StreamState>>` without any `bitvue-engine` changes. `bitvue-sidecar` calls
//! [`index_stream`] directly for its `index_stream` command -- there's no `Core::handle_command`
//! entry point for this (`Command::RunFullAnalysis` stays unused; see the sidecar's module doc).
//!
//! Modules: `ivf_av1` (the IVF/AV1 walk), `syntax` ([`get_frame_syntax`]), `timeline`
//! ([`get_timeline`], [`build_frame_index_map`]), `diagnostics` (the events they report).

mod diagnostics;
mod ivf_av1;
mod syntax;
mod timeline;

pub use syntax::get_frame_syntax;
pub use timeline::{build_frame_index_map, get_timeline};

use diagnostics::diagnostic_event;
#[cfg(test)]
use ivf_av1::frame_type_label;
use ivf_av1::index_ivf_av1;
#[cfg(test)]
use timeline::av1_timeline_type;

use bitvue_engine::{ContainerFormat, ContainerModel, UnitModel, UnitNode};
use bitvue_engine::{Core, StreamId};

/// The codec of the stream's indexed container; empty before [`index_stream`] has run.
fn indexed_codec(state: &bitvue_engine::StreamState) -> String {
    state
        .container
        .as_ref()
        .map(|c| c.codec.clone())
        .unwrap_or_default()
}

/// Index the given stream's already-open file: detect the container, parse its units, and write
/// `ContainerModel`/`UnitModel` into `StreamState`. Returns the resulting events (mirrors
/// `Core::handle_command`'s convention of reporting failures as `DiagnosticAdded` events rather
/// than a `Result`, since that's what every other stream-mutating operation in this codebase does).
///
/// Not cancellable -- convenience wrapper over [`index_stream_with_cancel`] with a flag that's
/// never set, for callers (all of this crate's own tests) that have no cancellation context.
pub fn index_stream(core: &Core, stream: StreamId) -> Vec<bitvue_engine::Event> {
    index_stream_with_cancel(core, stream, &std::sync::atomic::AtomicBool::new(false)).0
}

/// Same as [`index_stream`], but cooperatively cancellable: `cancel_flag` is checked once per
/// parsed IVF frame inside `index_ivf_av1`, the only genuinely long-running loop in this crate
/// (a whole stream's worth of per-frame OBU header parses, no pixel decode but still real work on
/// a long stream). `bitvue-sidecar`'s `index_stream` command handler is the real caller -- see its
/// module doc's "Concurrency model" section.
///
/// Returns `(events, cancelled)`. When `cancelled` is `true`, `events` is empty and
/// `StreamState.container`/`.units` are deliberately left untouched -- a cancelled index run
/// writes no partial state, matching "an aborted request has no observable effect other than not
/// completing" for every other command in this codebase.
pub fn index_stream_with_cancel(
    core: &Core,
    stream: StreamId,
    cancel_flag: &std::sync::atomic::AtomicBool,
) -> (Vec<bitvue_engine::Event>, bool) {
    let byte_cache = {
        let stream_state = core.get_stream(stream);
        let state = stream_state.read();
        match state.byte_cache.clone() {
            Some(cache) => cache,
            None => {
                return (
                    vec![diagnostic_event(
                        stream,
                        "No file open for this stream".to_string(),
                    )],
                    false,
                )
            }
        }
    };

    let len = byte_cache.len() as usize;
    let data = match byte_cache.read_range(0, len) {
        Ok(d) => d,
        Err(e) => {
            return (
                vec![diagnostic_event(
                    stream,
                    format!("Failed to read file: {e}"),
                )],
                false,
            )
        }
    };

    if data.len() < 4 || &data[0..4] != b"DKIF" {
        // Honest scope limit: MP4/MKV/TS containers and non-AV1 codecs aren't indexed yet.
        return (
            vec![diagnostic_event(
                stream,
                "Indexing is only implemented for IVF/AV1 streams so far".to_string(),
            )],
            false,
        );
    }

    let (ivf_header, units, frame_diagnostics) = match index_ivf_av1(data, stream, cancel_flag) {
        Ok(Some(result)) => result,
        Ok(None) => return (Vec::new(), true),
        Err(e) => {
            return (
                vec![diagnostic_event(
                    stream,
                    format!("Failed to parse IVF stream: {e}"),
                )],
                false,
            )
        }
    };

    (
        publish(core, stream, &ivf_header, units, frame_diagnostics),
        false,
    )
}

/// Writes the container and unit models of an indexed IVF into the stream's state; the events
/// saying so, then the per-frame diagnostics.
fn publish(
    core: &Core,
    stream: StreamId,
    ivf_header: &bitvue_av1_codec::ivf::IvfHeader,
    units: Vec<UnitNode>,
    frame_diagnostics: Vec<bitvue_engine::Event>,
) -> Vec<bitvue_engine::Event> {
    let unit_count = units.len();
    let container = ContainerModel {
        format: ContainerFormat::Ivf,
        codec: "av1".to_string(),
        track_count: 1,
        duration_ms: None,
        bitrate_bps: None,
        width: Some(ivf_header.width as u32),
        height: Some(ivf_header.height as u32),
        bit_depth: None,
        // `IvfHeader`'s two fields are named after the IVF timebase (`framerate_den` = the "rate"
        // at byte 16, `framerate_num` = the "scale" at byte 20), so fps = framerate_den /
        // framerate_num -- same reading as `bitvue-cli`'s `info`/`bd_rate`.
        frame_rate_num: (ivf_header.framerate_den > 0 && ivf_header.framerate_num > 0)
            .then_some(ivf_header.framerate_den),
        frame_rate_den: (ivf_header.framerate_den > 0 && ivf_header.framerate_num > 0)
            .then_some(ivf_header.framerate_num),
    };
    let unit_model = UnitModel {
        units,
        unit_count,
        frame_count: unit_count,
    };

    {
        let stream_state = core.get_stream(stream);
        let mut state = stream_state.write();
        state.container = Some(container);
        state.units = Some(unit_model);
    }

    let mut events = vec![
        bitvue_engine::Event::ModelUpdated {
            kind: bitvue_engine::event::ModelKind::Container,
            stream,
        },
        bitvue_engine::Event::ModelUpdated {
            kind: bitvue_engine::event::ModelKind::Units,
            stream,
        },
    ];
    events.extend(frame_diagnostics);
    events
}

#[cfg(test)]
mod edge_test;
#[cfg(test)]
mod ivf_av1_test;
#[cfg(test)]
mod tests;

#[cfg(test)]
bitvue_test_alloc::install!();
