//! [`get_timeline`] and [`build_frame_index_map`]: display order from the indexed units.

#[cfg(doc)]
use crate::index_stream;
use crate::indexed_codec;
use bitvue_engine::frame_identity::{FrameMetadata, TimelineMapper};
use bitvue_engine::timeline::TimelineBase;
use bitvue_engine::{Core, StreamId, UnitNode};

/// Builds a real display-order timeline from already-indexed units, via
/// `frame_identity::TimelineMapper`/`Av1TimelineExtractor` -- code that already existed in
/// `bitvue-engine`, is used by 9+ other modules (lanes, window, evidence, export, picture_stats),
/// and had zero production callers before this. No pixel decode needed: `TimelineMapper` only
/// needs per-frame `{pts, dts}`/size/type in *decode* order and sorts them into display order
/// itself (that's the whole point of the type -- see its own doc for the AV1 reordering case).
///
/// Deliberately does NOT write into `StreamState.timeline: Option<TimelineModel>` -- investigated
/// this before writing any code: `TimelineModel`/`stream_state.rs`'s own `TimelineFrame` have zero
/// non-definition references anywhere in the codebase, are never constructed by any production
/// code, and read as an early "Phase 1" placeholder superseded by the real "T4-1 deliverable"
/// (`timeline::TimelineBase`, this function's return type) that a real subsystem already depends
/// on. Retiring the dead `TimelineModel` type and giving `StreamState` a real timeline slot is a
/// `bitvue-engine`-internal cleanup, out of scope for this crate (which only ever adds data
/// through `Core`'s already-public accessors, never changes `bitvue-engine` itself).
pub fn get_timeline(core: &Core, stream: StreamId) -> Result<TimelineBase, String> {
    Ok(build_timeline_mapper(core, stream)?.build_timeline_av1())
}

/// Builds a real `bitvue_engine::frame_identity::FrameIndexMap` (PTS-based display/decode-order
/// mapping) from an already-indexed stream's units -- the one piece `compare`-adjacent
/// callers (e.g. `bitvue-sidecar`'s `create_compare_workspace`) need but can't build themselves
/// (`bitvue-engine` is a leaf crate, see the crate doc). Shared with [`get_timeline`] so the
/// `units` → `Vec<FrameMetadata>` extraction (and its `frame_type` string-translation subtlety,
/// documented below) only exists in one place.
pub fn build_frame_index_map(
    core: &Core,
    stream: StreamId,
) -> Result<bitvue_engine::frame_identity::FrameIndexMap, String> {
    Ok(build_timeline_mapper(core, stream)?.index_map().clone())
}

fn build_timeline_mapper(core: &Core, stream: StreamId) -> Result<TimelineMapper, String> {
    let (units, codec) = {
        let stream_state = core.get_stream(stream);
        let state = stream_state.read();
        let codec = indexed_codec(&state);
        let units = state
            .units
            .as_ref()
            .ok_or_else(|| "No units indexed for this stream -- has index_stream run?".to_string())?
            .units
            .clone();
        (units, codec)
    };

    // The timeline sorts frames by PTS and types them the AV1 way. An H.264 / H.265 / H.266
    // byte stream has no timestamps: its frames carry their display order (from POC) in the unit
    // list. So do VP9 frames: a hidden frame has no timestamp and no display position.
    if codec != "av1" {
        return Err(format!(
            "Timeline building is not available for this stream's codec ({codec:?}); an H.264 \
             / H.265 / H.266 / VP9 stream's frames carry their display order in the frame list"
        ));
    }

    // Units are already in decode order (`index_ivf_av1` assigns frame_index sequentially as it
    // walks the IVF chunk list) -- exactly what TimelineMapper::new expects.
    let frame_units: Vec<&UnitNode> = units.iter().filter(|u| u.frame_index.is_some()).collect();
    if frame_units.is_empty() {
        return Err("No frame units found -- has index_stream run for this stream?".to_string());
    }

    let frames: Vec<FrameMetadata> = frame_units
        .iter()
        .map(|u| FrameMetadata {
            pts: u.pts,
            dts: None,
        })
        .collect();
    let sizes: Vec<u64> = frame_units.iter().map(|u| u.size as u64).collect();
    // Av1TimelineExtractor::determine_marker matches literal "KEY_FRAME"/"INTRA_ONLY_FRAME"
    // strings -- NOT the generic default extractor's "I" shortcut, which index_ivf_av1's short
    // codes ("I"/"P"/"B") would otherwise silently fail to match, marking zero keyframes in an
    // otherwise-correct timeline. Translate at this call boundary only -- UnitNode.frame_type
    // itself stays "I"/"P"/"B" everywhere else (frontend, syntax display, etc.).
    let types: Vec<String> = frame_units
        .iter()
        .map(|u| String::from(av1_timeline_type(u.frame_type.as_deref())))
        .collect();

    Ok(TimelineMapper::new(
        format!("{stream:?}"),
        frames,
        sizes,
        types,
    ))
}

/// The literal frame-type string `Av1TimelineExtractor::determine_marker` matches for a frame's
/// short label (see the call site above for why a translation is needed at all).
pub(crate) fn av1_timeline_type(label: Option<&str>) -> &'static str {
    match label {
        Some("I") => "KEY_FRAME",
        Some("IO") => "INTRA_ONLY_FRAME",
        _ => "INTER_FRAME",
    }
}
