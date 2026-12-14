//! Dual-stream compare workspace (`docs/DEVELOPMENT_PHASES.md` Phase 7.5 MVP) -- sidecar IPC
//! wiring for `bitvue_engine::compare::CompareWorkspace` (PTS-based frame alignment via
//! `AlignmentEngine`) and `bitvue_engine::diff_heatmap` (real A/B luma diff heatmap), neither of
//! which had any sidecar exposure before this pass: `create_compare_workspace` previously only
//! existed inside `main.rs`'s `unknown_method_returns_internal_error` test, asserting it does
//! NOT exist. Both engine modules are fully implemented, well-tested, stream-agnostic logic --
//! this module is pure orchestration glue (build a `FrameIndexMap` per stream, construct the
//! workspace, fetch decoded luma planes, call into the engine), not new algorithm work.
//!
//! Session state (the constructed `CompareWorkspace`) lives in a `Mutex<Option<...>>` held by
//! `main.rs` (`CompareSlot`), same pattern as `DebugYuvSlot` -- it's cross-stream (A+B) derived
//! state, not per-`StreamId` state `Core` itself owns.
//!
//! **AV1-only for now**: `FrameIndexMap` construction goes through
//! `bitvue_indexer::build_frame_index_map`, which inherits `get_timeline`'s existing AV1-only
//! guard (`bitvue-indexer/src/lib.rs`'s module doc). Matches this crate's whole product path.

use bitvue_engine::{CompareWorkspace, Core, DiffHeatmapData, DiffMode, StreamId, SyncMode};
use bitvue_protocol::{Request, Response, WireErrorCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::command_support::wire_failure;
use crate::decode_bridge;
use crate::decode_session::{decode_frame, DecodeCursor, DecodeSessionError, DecodeSessions};

pub type CompareSlot = Arc<Mutex<Option<CompareWorkspace>>>;

/// Reads `(width, height)` from a stream's already-indexed `ContainerModel` -- same field
/// `get_stream_info`'s `container_model_to_json` reads (`main.rs`).
fn stream_dimensions(core: &Core, stream: StreamId) -> Result<(u32, u32), String> {
    let stream_state = core.get_stream(stream);
    let state = stream_state.read();
    let container = state
        .container
        .as_ref()
        .ok_or_else(|| "stream not indexed -- has index_stream run?".to_string())?;
    let width = container
        .width
        .ok_or_else(|| "stream has no known width".to_string())?;
    let height = container
        .height
        .ok_or_else(|| "stream has no known height".to_string())?;
    Ok((width, height))
}

/// Strips row-stride padding down to a tight `width * height` buffer -- `DiffHeatmapData::
/// from_luma_planes` asserts an exact `(width * height)` length, but `decode_bridge`'s decoded
/// luma plane is `y_stride * height` bytes wide with `y_stride` possibly `> width` (decoder
/// padding). Getting this wrong (e.g. using `width` as the row pitch when reading the source
/// buffer) reproduces the exact "stride metadata pollution" bug class already found and fixed
/// once in this codebase for `YuvViewerPanel` -- see this project's history for why this can't be
/// skipped even when it looks like `y_stride == width` in today's fixtures.
fn destride_luma(bytes: &[u8], y_stride: usize, width: u32, height: u32) -> Vec<u8> {
    let width = width as usize;
    let height = height as usize;
    let mut out = Vec::with_capacity(width * height);
    for row in 0..height {
        let start = row * y_stride;
        out.extend_from_slice(&bytes[start..start + width]);
    }
    out
}

/// Where [`resolve_diff_heatmap`] gets a stream's decoded frames: a forward decode cursor per
/// stream, so a caller visiting ascending indices decodes each packet once instead of decoding
/// from the stream start for every frame (#832).
enum FrameSource<'a> {
    /// The data plane's per-stream sessions (`get_decoded_frame_yuv`): a single diff request
    /// shows the frames the A/B preview panes are showing, so it continues their decoders.
    Shared(&'a DecodeSessions),
    /// A whole-stream scan's own cursors (A, B), so the scan neither restarts the preview's
    /// decoders nor is restarted by them.
    Owned(Box<[Option<DecodeCursor>; 2]>),
}

impl FrameSource<'_> {
    /// One stream's decoded luma plane for one frame (decode order), de-strided to
    /// `width * height` bytes. The bytes are the stream's current ones: a reopened stream has a
    /// new `ByteCache`, so its cursor starts over.
    fn luma(
        &mut self,
        core: &Core,
        stream: StreamId,
        frame_index: usize,
        cancel_flag: &AtomicBool,
    ) -> Result<Vec<u8>, DiffFrameError> {
        let byte_cache = crate::command_support::open_byte_cache(core, stream)
            .ok_or_else(|| DiffFrameError::Other("stream not open".to_string()))?;
        let identity = Arc::as_ptr(&byte_cache) as usize;
        let data = crate::command_support::read_all(&byte_cache);
        let decoded = match self {
            FrameSource::Shared(sessions) => sessions
                .get_decoded_frame_yuv(stream, identity, data, frame_index, cancel_flag)
                .map(|wire| (wire.bytes, wire.descriptor)),
            FrameSource::Owned(cursors) => {
                let slot = &mut cursors[usize::from(stream == StreamId::B)];
                decode_frame(slot, identity, data, frame_index, cancel_flag).map(|frame| {
                    let wire = decode_bridge::to_wire(&frame);
                    (wire.bytes, wire.descriptor)
                })
            }
        };
        let (bytes, descriptor) = decoded.map_err(|e| match e {
            DecodeSessionError::Cancelled => DiffFrameError::Cancelled,
            DecodeSessionError::Other(message) => DiffFrameError::Other(message),
        })?;
        Ok(destride_luma(
            &bytes[..descriptor.y_len],
            descriptor.y_stride,
            descriptor.width,
            descriptor.height,
        ))
    }
}

/// No params -- always operates on whichever streams are currently open as A/B. Requires both to
/// be open AND indexed (`index_stream` already run for each) so `build_frame_index_map` can build
/// a real PTS-based `FrameIndexMap` for both.
pub fn create_compare_workspace(core: &Core, slot: &CompareSlot, request: &Request) -> Response {
    let index_a = match bitvue_indexer::build_frame_index_map(core, StreamId::A) {
        Ok(m) => m,
        Err(message) => return wire_failure(request.id, WireErrorCode::NotFound, message),
    };
    let index_b = match bitvue_indexer::build_frame_index_map(core, StreamId::B) {
        Ok(m) => m,
        Err(message) => return wire_failure(request.id, WireErrorCode::NotFound, message),
    };
    let resolution_a = match stream_dimensions(core, StreamId::A) {
        Ok(dims) => dims,
        Err(message) => return wire_failure(request.id, WireErrorCode::NotFound, message),
    };
    let resolution_b = match stream_dimensions(core, StreamId::B) {
        Ok(dims) => dims,
        Err(message) => return wire_failure(request.id, WireErrorCode::NotFound, message),
    };

    let workspace = CompareWorkspace::new(index_a, index_b, resolution_a, resolution_b);
    let res_info = workspace.resolution_info();
    let alignment = &workspace.alignment;
    // A purpose-built summary via the getters, not a raw `serde_json::to_value(&workspace)` --
    // `CompareWorkspace` derives `Serialize` for its own internal-state reasons, but a raw dump
    // would (a) omit `total_frames`/`is_diff_enabled()`/`ResolutionInfo`'s and `AlignmentEngine`'s
    // own derived getters (methods, not struct fields) and (b) leak the full per-frame
    // `stream_a`/`stream_b`/`alignment.frame_pairs` data into every response -- real per-frame
    // alignment goes through `get_aligned_frame` (one request per query), not a client-side scan
    // of a bulk-dumped pair list.
    let response = Response::success(
        request.id,
        serde_json::json!({
            "total_frames": workspace.total_frames(),
            "diff_enabled": workspace.is_diff_enabled(),
            "disable_reason": workspace.disable_reason(),
            "sync_mode": workspace.sync_mode(),
            "manual_offset": workspace.manual_offset(),
            "resolution_info": {
                "stream_a": res_info.stream_a,
                "stream_b": res_info.stream_b,
                "tolerance": res_info.tolerance,
                "is_compatible": res_info.is_compatible(),
                "mismatch_percentage": res_info.mismatch_percentage(),
                "is_exact_match": res_info.is_exact_match(),
                "scale_indicator": res_info.scale_indicator(),
            },
            "alignment": {
                // Raw enum variants (`PtsExact`/`PtsNearest`/`DisplayIdx`, `High`/`Medium`/`Low`),
                // not `display_text()`'s human strings ("PTS Exact" etc.) -- matches
                // `frontend/types/video.ts`'s `AlignmentMethod`/`AlignmentConfidence` enums, whose
                // frontend-side `display_text()`-equivalent formatting (if ever needed) belongs on
                // the frontend, not baked into the wire value.
                "method": alignment.method,
                "confidence": alignment.confidence,
                "gap_count": alignment.gap_count,
                "gap_percentage": alignment.gap_percentage(),
                "total_pairs": alignment.frame_pairs.len(),
            },
        }),
    );
    *slot.lock().unwrap() = Some(workspace);
    response
}

fn with_workspace<T>(
    slot: &CompareSlot,
    request_id: u32,
    f: impl FnOnce(&CompareWorkspace) -> T,
) -> Result<T, Response> {
    let guard = slot.lock().unwrap();
    match guard.as_ref() {
        Some(workspace) => Ok(f(workspace)),
        None => Err(wire_failure(
            request_id,
            WireErrorCode::NotFound,
            "no compare workspace -- call create_compare_workspace first",
        )),
    }
}

fn with_workspace_mut(
    slot: &CompareSlot,
    request_id: u32,
    f: impl FnOnce(&mut CompareWorkspace),
) -> Result<(), Response> {
    let mut guard = slot.lock().unwrap();
    match guard.as_mut() {
        Some(workspace) => {
            f(workspace);
            Ok(())
        }
        None => Err(wire_failure(
            request_id,
            WireErrorCode::NotFound,
            "no compare workspace -- call create_compare_workspace first",
        )),
    }
}

#[derive(serde::Deserialize)]
pub struct GetAlignedFrameParams {
    stream_a_frame_idx: usize,
}

pub fn get_aligned_frame(slot: &CompareSlot, request: &Request) -> Response {
    let params: GetAlignedFrameParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };

    match with_workspace(slot, request.id, |workspace| {
        workspace.get_aligned_frame(params.stream_a_frame_idx)
    }) {
        Ok(Some((stream_b_frame_idx, quality))) => Response::success(
            request.id,
            serde_json::json!({
                "stream_b_frame_idx": stream_b_frame_idx,
                "quality": quality,
            }),
        ),
        Ok(None) => Response::success(
            request.id,
            serde_json::json!({ "stream_b_frame_idx": null, "quality": null }),
        ),
        Err(response) => response,
    }
}

#[derive(serde::Deserialize)]
pub struct SetSyncModeParams {
    mode: SyncMode,
}

pub fn set_sync_mode(slot: &CompareSlot, request: &Request) -> Response {
    let params: SetSyncModeParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };
    match with_workspace_mut(slot, request.id, |workspace| {
        workspace.set_sync_mode(params.mode)
    }) {
        Ok(()) => Response::success(request.id, serde_json::json!({ "sync_mode": params.mode })),
        Err(response) => response,
    }
}

#[derive(serde::Deserialize)]
pub struct SetManualOffsetParams {
    offset: i32,
}

pub fn set_manual_offset(slot: &CompareSlot, request: &Request) -> Response {
    let params: SetManualOffsetParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };
    match with_workspace_mut(slot, request.id, |workspace| {
        workspace.set_manual_offset(params.offset)
    }) {
        Ok(()) => Response::success(
            request.id,
            serde_json::json!({ "manual_offset": params.offset }),
        ),
        Err(response) => response,
    }
}

pub fn reset_offset(slot: &CompareSlot, request: &Request) -> Response {
    match with_workspace_mut(slot, request.id, |workspace| workspace.reset_offset()) {
        Ok(()) => Response::success(request.id, serde_json::json!({ "manual_offset": 0 })),
        Err(response) => response,
    }
}

/// Why [`resolve_diff_heatmap`] couldn't produce a heatmap for one frame -- shared between
/// [`get_diff_frame`] (maps each variant to a wire error) and [`find_first_diff_frame`] (treats
/// [`NoAlignedFrame`](DiffFrameError::NoAlignedFrame) as a skippable per-frame gap, everything
/// else as a real scan-aborting failure -- see that function's doc).
enum DiffFrameError {
    DiffDisabled(String),
    NoAlignedFrame,
    ResolutionMismatch { a: (u32, u32), b: (u32, u32) },
    Cancelled,
    Other(String),
}

impl DiffFrameError {
    fn into_response(self, id: u32) -> Response {
        match self {
            DiffFrameError::DiffDisabled(reason) => {
                wire_failure(id, WireErrorCode::InvalidData, reason)
            }
            DiffFrameError::NoAlignedFrame => wire_failure(
                id,
                WireErrorCode::FrameNotFound,
                "no aligned stream B frame for this stream A frame",
            ),
            DiffFrameError::ResolutionMismatch { a, b } => wire_failure(
                id,
                WireErrorCode::InvalidData,
                format!(
                    "diff frame requires an exact resolution match (A={}x{}, B={}x{}) -- small \
                     tolerance-based resolution differences aren't supported by this pass",
                    a.0, a.1, b.0, b.1
                ),
            ),
            DiffFrameError::Cancelled => wire_failure(id, WireErrorCode::Cancelled, "cancelled"),
            DiffFrameError::Other(message) => {
                wire_failure(id, WireErrorCode::FrameNotFound, message)
            }
        }
    }
}

/// Resolves the B frame for `stream_a_frame_idx` -- `stream_b_frame_idx` when the caller names one
/// (the desktop passes the B frame it shows, #714), else the PTS-aligned one -- fetches both
/// streams' decoded luma
/// planes from `frames` (the same decode `decode_bridge::get_decoded_frame_yuv` runs, continued
/// where the stream's cursor left off), and returns a real `DiffHeatmapData` (half-res, per
/// `diff_heatmap.rs`'s existing spec).
/// `is_diff_enabled()` only guards a *tolerance-based* "compatible" resolution check
/// (`ResolutionInfo::is_compatible`, this module's doc) -- `DiffHeatmapData::from_luma_planes`
/// asserts an EXACT `width * height` match on both planes, so a compatible-but-not-identical pair
/// would panic there instead of returning a clean error; this guards the stricter exact-match
/// requirement explicitly rather than letting that assert fire.
fn resolve_diff_heatmap(
    core: &Core,
    frames: &mut FrameSource,
    workspace: &CompareWorkspace,
    stream_a_frame_idx: usize,
    stream_b_frame_idx: Option<usize>,
    mode: DiffMode,
    cancel_flag: &AtomicBool,
) -> Result<DiffHeatmapData, DiffFrameError> {
    if !workspace.is_diff_enabled() {
        return Err(DiffFrameError::DiffDisabled(
            workspace
                .disable_reason()
                .unwrap_or("diff overlays disabled")
                .to_string(),
        ));
    }
    let stream_b_frame_idx = match stream_b_frame_idx {
        Some(index) => index,
        None => match workspace.get_aligned_frame(stream_a_frame_idx) {
            Some((index, _quality)) => index,
            None => return Err(DiffFrameError::NoAlignedFrame),
        },
    };

    let (width, height) = stream_dimensions(core, StreamId::A).map_err(DiffFrameError::Other)?;
    let resolution_b = stream_dimensions(core, StreamId::B).map_err(DiffFrameError::Other)?;
    if (width, height) != resolution_b {
        return Err(DiffFrameError::ResolutionMismatch {
            a: (width, height),
            b: resolution_b,
        });
    }

    let luma_a = frames.luma(core, StreamId::A, stream_a_frame_idx, cancel_flag)?;
    let luma_b = frames.luma(core, StreamId::B, stream_b_frame_idx, cancel_flag)?;
    debug_assert_eq!(
        luma_a.len(),
        luma_b.len(),
        "exact resolution match was just checked above"
    );

    Ok(DiffHeatmapData::from_luma_planes(
        &luma_a, &luma_b, width, height, mode,
    ))
}

#[derive(serde::Deserialize)]
pub struct GetDiffFrameParams {
    stream_a_frame_idx: usize,
    /// The B frame to diff against. Omitted: the PTS-aligned B frame. The desktop always passes
    /// the B frame on screen, so with Sync Off or a moved B the map compares the pair the user
    /// sees, not A against itself (#714).
    #[serde(default)]
    stream_b_frame_idx: Option<usize>,
    mode: DiffMode,
}

/// A structured JSON grid, same reasoning as `get_frame_analysis`'s sibling commands -- not raw
/// pixel bytes, so no data-plane binary framing needed. Decodes through the data plane's
/// `sessions` (see [`FrameSource::Shared`]); `cancel_flag` is checked as those decode.
pub fn get_diff_frame(
    core: &Core,
    slot: &CompareSlot,
    sessions: &DecodeSessions,
    request: &Request,
    cancel_flag: &AtomicBool,
) -> Response {
    let params: GetDiffFrameParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };

    let mut frames = FrameSource::Shared(sessions);
    match with_workspace(slot, request.id, |workspace| {
        resolve_diff_heatmap(
            core,
            &mut frames,
            workspace,
            params.stream_a_frame_idx,
            params.stream_b_frame_idx,
            params.mode,
            cancel_flag,
        )
    }) {
        Ok(Ok(heatmap)) => Response::success(
            request.id,
            serde_json::to_value(&heatmap).expect("DiffHeatmapData always serializes"),
        ),
        Ok(Err(err)) => err.into_response(request.id),
        Err(response) => response,
    }
}

/// PARITY_CHECKLIST.md CMP-04 -- scans stream A frame by frame (0..`total_frames`) for the first
/// one whose real diff heatmap (`resolve_diff_heatmap`, `DiffMode::Abs`) has ANY non-zero value.
/// `Abs` mode's per-heatmap-cell average is `sum(|lumaA - lumaB|) / 4` over each 2x2 source pixel
/// block (`DiffHeatmapData::from_luma_planes`'s doc) -- since every term is non-negative, that
/// average is exactly zero if and only if all 4 source pixels are identical, so "heatmap max > 0"
/// is an exact (not approximate) test for "at least one pixel differs somewhere in this frame",
/// reusing the existing half-res heatmap rather than a separate full-res byte-equality pass.
///
/// A per-frame `NoAlignedFrame` gap (`DiffFrameError`'s doc) is skipped, not fatal -- expected
/// near stream boundaries when PTS alignment has real gaps. Every other error (diff disabled,
/// resolution mismatch, decode failure) is a workspace-wide or otherwise real condition that
/// won't get better by continuing the scan, so it aborts immediately as a failure response
/// instead of silently skipping up to `total_frames` frames' worth of the same error.
///
/// The scan keeps one decode cursor per stream ([`FrameSource::Owned`]): stream A's indices only
/// go up and stream B's aligned ones normally do too, so each stream is decoded once, O(n) in
/// all, where decoding every frame from the stream start was O(n^2) (#832). A B index behind the
/// cursor (an alignment that steps back) restarts that cursor, as a from-scratch decode would.
/// Same cancellation-cost class as `index_stream`/`get_thumbnails`/debug-YUV's
/// `find_first_diff_frame` -- `cancel_flag` is checked once per frame and once per decoded packet
/// (see `main.rs`'s "Concurrency model" doc).
pub fn find_first_diff_frame(
    core: &Core,
    slot: &CompareSlot,
    request: &Request,
    cancel_flag: &AtomicBool,
) -> Response {
    let total_frames = match with_workspace(slot, request.id, |workspace| workspace.total_frames())
    {
        Ok(n) => n,
        Err(response) => return response,
    };

    let mut frames = FrameSource::Owned(Box::new([None, None]));
    let mut checked = 0usize;
    for stream_a_frame_idx in 0..total_frames {
        if cancel_flag.load(Ordering::SeqCst) {
            return wire_failure(request.id, WireErrorCode::Cancelled, "cancelled");
        }

        let result = with_workspace(slot, request.id, |workspace| {
            resolve_diff_heatmap(
                core,
                &mut frames,
                workspace,
                stream_a_frame_idx,
                None,
                DiffMode::Abs,
                cancel_flag,
            )
        });
        let heatmap = match result {
            Ok(Ok(heatmap)) => heatmap,
            Ok(Err(DiffFrameError::NoAlignedFrame)) => continue,
            Ok(Err(err)) => return err.into_response(request.id),
            Err(response) => return response,
        };
        checked += 1;

        if heatmap.max_value > 0.0 {
            return Response::success(
                request.id,
                serde_json::json!({
                    "frame_index": stream_a_frame_idx,
                    "total_checked": checked,
                }),
            );
        }
    }

    Response::success(
        request.id,
        serde_json::json!({ "frame_index": null, "total_checked": checked }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        fresh_compare_state, open_and_index_real_fixture_as_both_streams, open_real_fixture,
    };

    /// A stream that is not open is `Other("stream not open")` from either frame source; the
    /// wire never reaches this (`stream_dimensions` answers first), so it is pinned here.
    #[test]
    fn luma_of_a_stream_that_is_not_open_is_stream_not_open() {
        let core = Core::new();
        let sessions = DecodeSessions::new();
        let flag = AtomicBool::new(false);
        for mut source in [
            FrameSource::Shared(&sessions),
            FrameSource::Owned(Box::new([None, None])),
        ] {
            for stream in [StreamId::A, StreamId::B] {
                match source.luma(&core, stream, 0, &flag) {
                    Err(DiffFrameError::Other(message)) => assert_eq!(message, "stream not open"),
                    _ => panic!("expected stream not open"),
                }
            }
        }
    }

    #[test]
    fn create_compare_workspace_end_to_end_builds_a_real_workspace() {
        let core = Core::new();
        let _fixtures = open_and_index_real_fixture_as_both_streams(&core);
        let compare_state = fresh_compare_state();

        let response = create_compare_workspace(
            &core,
            &compare_state,
            &Request {
                id: 501,
                method: "create_compare_workspace".to_string(),
                params: serde_json::json!({}),
            },
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert!(result["total_frames"].as_u64().unwrap() > 0);
        assert_eq!(
            result["diff_enabled"], true,
            "identical-resolution streams must have diff overlays enabled: {result:?}"
        );
        assert!(result["disable_reason"].is_null());
        assert_eq!(
            result["resolution_info"]["is_compatible"], true,
            "identical streams must report resolution-compatible: {result:?}"
        );
        assert_eq!(result["resolution_info"]["is_exact_match"], true);
        assert_eq!(result["resolution_info"]["mismatch_percentage"], 0.0);
        assert_eq!(
            result["alignment"]["method"], "PtsExact",
            "identical streams' PTS values must align exactly: {result:?}"
        );
        assert_eq!(result["alignment"]["gap_count"], 0);
        assert!(result["alignment"]["total_pairs"].as_u64().unwrap() > 0);
        assert!(compare_state.lock().unwrap().is_some());
    }

    #[test]
    fn create_compare_workspace_without_indexing_is_not_found() {
        let core = Core::new();
        let _fixture = open_real_fixture(&core, "A");
        let _fixture = open_real_fixture(&core, "B");
        // Deliberately no index_stream calls -- build_frame_index_map requires indexed units.
        let compare_state = fresh_compare_state();

        let response = create_compare_workspace(
            &core,
            &compare_state,
            &Request {
                id: 502,
                method: "create_compare_workspace".to_string(),
                params: serde_json::json!({}),
            },
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
        assert!(compare_state.lock().unwrap().is_none());
    }

    #[test]
    fn get_aligned_frame_end_to_end_returns_a_real_exact_pair() {
        let core = Core::new();
        let _fixtures = open_and_index_real_fixture_as_both_streams(&core);
        let compare_state = fresh_compare_state();
        create_compare_workspace(
            &core,
            &compare_state,
            &Request {
                id: 510,
                method: "create_compare_workspace".to_string(),
                params: serde_json::json!({}),
            },
        );

        let response = get_aligned_frame(
            &compare_state,
            &Request {
                id: 511,
                method: "get_aligned_frame".to_string(),
                params: serde_json::json!({"stream_a_frame_idx": 0}),
            },
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(
            result["stream_b_frame_idx"], 0,
            "identical streams' frame 0 must align to frame 0: {result:?}"
        );
        assert_eq!(result["quality"], "Exact");
    }

    #[test]
    fn get_aligned_frame_without_a_workspace_is_not_found() {
        let compare_state = fresh_compare_state();
        let response = get_aligned_frame(
            &compare_state,
            &Request {
                id: 512,
                method: "get_aligned_frame".to_string(),
                params: serde_json::json!({"stream_a_frame_idx": 0}),
            },
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }

    #[test]
    fn set_sync_mode_and_manual_offset_and_reset_offset_round_trip() {
        let core = Core::new();
        let _fixtures = open_and_index_real_fixture_as_both_streams(&core);
        let compare_state = fresh_compare_state();
        create_compare_workspace(
            &core,
            &compare_state,
            &Request {
                id: 520,
                method: "create_compare_workspace".to_string(),
                params: serde_json::json!({}),
            },
        );

        let response = set_sync_mode(
            &compare_state,
            &Request {
                id: 521,
                method: "set_sync_mode".to_string(),
                params: serde_json::json!({"mode": "Playhead"}),
            },
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        assert_eq!(response.result.unwrap()["sync_mode"], "Playhead");
        assert_eq!(
            compare_state.lock().unwrap().as_ref().unwrap().sync_mode(),
            bitvue_engine::SyncMode::Playhead
        );

        let response = set_manual_offset(
            &compare_state,
            &Request {
                id: 522,
                method: "set_manual_offset".to_string(),
                params: serde_json::json!({"offset": 5}),
            },
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        assert_eq!(response.result.unwrap()["manual_offset"], 5);
        assert_eq!(
            compare_state
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .manual_offset(),
            5
        );

        let response = reset_offset(
            &compare_state,
            &Request {
                id: 523,
                method: "reset_offset".to_string(),
                params: serde_json::json!({}),
            },
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        assert_eq!(response.result.unwrap()["manual_offset"], 0);
        assert_eq!(
            compare_state
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .manual_offset(),
            0
        );
    }

    #[test]
    fn get_diff_frame_identical_streams_is_an_all_zero_heatmap() {
        // A real, non-degenerate check of the actual de-stride + diff math -- if
        // `destride_luma`'s row-pitch handling were wrong (the exact "stride metadata pollution"
        // bug class this module's doc warns about), diffing a stream against ITSELF would NOT
        // come back all-zero (misaligned rows would show spurious diffs), so this genuinely
        // exercises the risky part, not just "did it return 200 OK".
        let core = Core::new();
        let _fixtures = open_and_index_real_fixture_as_both_streams(&core);
        let compare_state = fresh_compare_state();
        create_compare_workspace(
            &core,
            &compare_state,
            &Request {
                id: 530,
                method: "create_compare_workspace".to_string(),
                params: serde_json::json!({}),
            },
        );

        for mode in ["abs", "signed"] {
            let response = get_diff_frame(
                &core,
                &compare_state,
                &DecodeSessions::new(),
                &Request {
                    id: 531,
                    method: "get_diff_frame".to_string(),
                    params: serde_json::json!({"stream_a_frame_idx": 0, "mode": mode}),
                },
                &AtomicBool::new(false),
            );
            assert!(
                response.ok,
                "expected ok response for mode {mode}, got {response:?}"
            );
            let result = response.result.unwrap();
            assert!(result["heatmap_width"].as_u64().unwrap() > 0);
            assert!(result["heatmap_height"].as_u64().unwrap() > 0);
            assert_eq!(
                result["min_value"], 0.0,
                "identical streams (mode {mode}) must have zero min diff: {result:?}"
            );
            assert_eq!(
                result["max_value"], 0.0,
                "identical streams (mode {mode}) must have zero max diff: {result:?}"
            );
            let values = result["values"].as_array().unwrap();
            assert!(values.iter().all(|v| v.as_f64().unwrap() == 0.0));
        }
    }

    /// #714: with Sync Off the desktop shows A at frame 7 and B at frame 0. Same clip as both
    /// streams, so the PTS-aligned B frame for A=7 is 7 and the old call (no B index) diffed A
    /// against itself: all zero while the screen showed two different pictures.
    #[test]
    fn get_diff_frame_uses_the_named_stream_b_frame() {
        let core = Core::new();
        let _fixtures = open_and_index_real_fixture_as_both_streams(&core);
        let compare_state = fresh_compare_state();
        create_compare_workspace(
            &core,
            &compare_state,
            &Request {
                id: 540,
                method: "create_compare_workspace".to_string(),
                params: serde_json::json!({}),
            },
        );
        let diff = |params: serde_json::Value| {
            get_diff_frame(
                &core,
                &compare_state,
                &DecodeSessions::new(),
                &Request {
                    id: 541,
                    method: "get_diff_frame".to_string(),
                    params,
                },
                &AtomicBool::new(false),
            )
        };
        let max_of = |response: Response| {
            assert!(response.ok, "{response:?}");
            response.result.unwrap()["max_value"].as_f64().unwrap()
        };

        // Omitted: the PTS-aligned B frame (itself) -- unchanged behaviour.
        assert_eq!(
            max_of(diff(
                serde_json::json!({"stream_a_frame_idx": 7, "mode": "abs"})
            )),
            0.0
        );
        // Named and equal to A: still zero.
        assert_eq!(
            max_of(diff(serde_json::json!(
                {"stream_a_frame_idx": 7, "stream_b_frame_idx": 7, "mode": "abs"}
            ))),
            0.0
        );
        // Named and different (the pair on screen): a real, non-zero difference, both ways.
        let a7_b0 = max_of(diff(serde_json::json!(
            {"stream_a_frame_idx": 7, "stream_b_frame_idx": 0, "mode": "abs"}
        )));
        let a0_b7 = max_of(diff(serde_json::json!(
            {"stream_a_frame_idx": 0, "stream_b_frame_idx": 7, "mode": "abs"}
        )));
        assert!(a7_b0 > 0.0, "A=7 vs B=0 must differ, got max {a7_b0}");
        // |a - b| is symmetric: swapping the pair gives the same abs heatmap maximum.
        assert_eq!(a7_b0, a0_b7);
        // Signed mode flips sign when the pair is swapped (metamorphic).
        let signed = |a: usize, b: usize| {
            let response = diff(serde_json::json!(
                {"stream_a_frame_idx": a, "stream_b_frame_idx": b, "mode": "signed"}
            ));
            assert!(response.ok, "{response:?}");
            let r = response.result.unwrap();
            (
                r["min_value"].as_f64().unwrap(),
                r["max_value"].as_f64().unwrap(),
            )
        };
        let (min_ab, max_ab) = signed(7, 0);
        let (min_ba, max_ba) = signed(0, 7);
        assert_eq!((min_ab, max_ab), (-max_ba, -min_ba));

        // Past B's last frame (end of stream): an error, not a silent zero map.
        let response = diff(serde_json::json!(
            {"stream_a_frame_idx": 0, "stream_b_frame_idx": 10_000, "mode": "abs"}
        ));
        assert!(!response.ok, "{response:?}");
        // A negative or non-integer B index is a parameter error.
        for bad in [
            serde_json::json!(-1),
            serde_json::json!("0"),
            serde_json::json!(1.5),
        ] {
            let response = diff(serde_json::json!(
                {"stream_a_frame_idx": 0, "stream_b_frame_idx": bad, "mode": "abs"}
            ));
            assert!(!response.ok);
            assert_eq!(response.error.unwrap().code, WireErrorCode::InvalidData);
        }
    }

    #[test]
    fn get_diff_frame_without_a_workspace_is_not_found() {
        let core = Core::new();
        let compare_state = fresh_compare_state();
        let response = get_diff_frame(
            &core,
            &compare_state,
            &DecodeSessions::new(),
            &Request {
                id: 532,
                method: "get_diff_frame".to_string(),
                params: serde_json::json!({"stream_a_frame_idx": 0, "mode": "abs"}),
            },
            &AtomicBool::new(false),
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }

    #[test]
    fn find_first_diff_frame_ab_genuinely_misaligned_content_finds_a_real_diff() {
        // Same fixture opened as both A and B (no second same-resolution-but-different-content
        // AV1 IVF fixture exists in this repo, and this project's own convention is to not add
        // third-party test data just to manufacture one -- see project memory on that). Instead,
        // `set_manual_offset` deliberately misaligns A against B: since both streams share
        // identical PTS values 1:1, offsetting by +5 pairs stream A frame N against stream B
        // frame N+5 -- genuinely different content (this is a real, changing test-pattern video,
        // not a static image), so this exercises the real "found a diff" path without needing a
        // second fixture.
        let core = Core::new();
        let _fixtures = open_and_index_real_fixture_as_both_streams(&core);
        let compare_state = fresh_compare_state();
        create_compare_workspace(
            &core,
            &compare_state,
            &Request {
                id: 543,
                method: "create_compare_workspace".to_string(),
                params: serde_json::json!({}),
            },
        );
        let offset_response = set_manual_offset(
            &compare_state,
            &Request {
                id: 544,
                method: "set_manual_offset".to_string(),
                params: serde_json::json!({"offset": 5}),
            },
        );
        assert!(
            offset_response.ok,
            "expected ok response, got {offset_response:?}"
        );

        let response = find_first_diff_frame(
            &core,
            &compare_state,
            &Request {
                id: 545,
                method: "find_first_diff_frame_ab".to_string(),
                params: serde_json::json!({}),
            },
            &AtomicBool::new(false),
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(
            result["frame_index"], 0,
            "a +5 manual offset against a real changing video must be caught immediately, not \
             silently reported as no diff: {result:?}"
        );
        assert_eq!(result["total_checked"], 1);
    }

    #[test]
    fn find_first_diff_frame_ab_without_a_workspace_is_not_found() {
        let core = Core::new();
        let compare_state = fresh_compare_state();
        let response = find_first_diff_frame(
            &core,
            &compare_state,
            &Request {
                id: 545,
                method: "find_first_diff_frame_ab".to_string(),
                params: serde_json::json!({}),
            },
            &AtomicBool::new(false),
        );
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::NotFound);
    }

    #[test]
    fn find_first_diff_frame_ab_stops_early_when_already_cancelled() {
        let core = Core::new();
        let _fixtures = open_and_index_real_fixture_as_both_streams(&core);
        let compare_state = fresh_compare_state();
        create_compare_workspace(
            &core,
            &compare_state,
            &Request {
                id: 546,
                method: "create_compare_workspace".to_string(),
                params: serde_json::json!({}),
            },
        );

        let response = find_first_diff_frame(
            &core,
            &compare_state,
            &Request {
                id: 547,
                method: "find_first_diff_frame_ab".to_string(),
                params: serde_json::json!({}),
            },
            &AtomicBool::new(true),
        );
        assert!(
            !response.ok,
            "expected a failure response, got {response:?}"
        );
        assert_eq!(response.error.unwrap().code, WireErrorCode::Cancelled);
    }

    use crate::test_support::{open_fixture_bytes, AV1_IVF_FIXTURE};
    use proptest::prelude::*;

    const NO_WORKSPACE: &str = "no compare workspace -- call create_compare_workspace first";
    const NO_ALIGNED: &str = "no aligned stream B frame for this stream A frame";
    const FIXTURE_194X72: &[u8] = include_bytes!("../../../test_data/av1_aomenc_194x72.ivf");

    fn req(method: &str, params: serde_json::Value) -> Request {
        Request {
            id: 77,
            method: method.to_string(),
            params,
        }
    }

    /// An IVF whose packets are the fixture's frames `frames[i]`, stamped with `pts[i]`.
    fn ivf_with_pts(pts: &[u64], frames: &[usize]) -> Vec<u8> {
        let (_hdr, packets) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let mut out = AV1_IVF_FIXTURE[..32].to_vec();
        out[24..28].copy_from_slice(&(frames.len() as u32).to_le_bytes());
        for (&p, &i) in pts.iter().zip(frames) {
            let data = &packets[i].data;
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&p.to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    /// The fixture's first `n` frames, pts 0..n.
    fn first_frames(n: usize) -> Vec<u8> {
        let idx: Vec<usize> = (0..n).collect();
        let pts: Vec<u64> = (0..n as u64).collect();
        ivf_with_pts(&pts, &idx)
    }

    /// Opens and indexes `a` and `b`, then builds the workspace; returns its summary.
    fn workspace_of(core: &Core, slot: &CompareSlot, a: &[u8], b: &[u8]) -> serde_json::Value {
        let _fixture = open_fixture_bytes(core, "A", a);
        let _fixture = open_fixture_bytes(core, "B", b);
        for stream in ["A", "B"] {
            let response = crate::dispatch(
                core,
                &req("index_stream", serde_json::json!({ "stream": stream })),
            );
            assert!(response.ok, "{response:?}");
        }
        let response = create_compare_workspace(core, slot, &req("c", serde_json::json!({})));
        assert!(response.ok, "{response:?}");
        response.result.unwrap()
    }

    fn aligned(slot: &CompareSlot, index: usize) -> serde_json::Value {
        let response = get_aligned_frame(
            slot,
            &req("g", serde_json::json!({ "stream_a_frame_idx": index })),
        );
        assert!(response.ok, "{response:?}");
        response.result.unwrap()
    }

    fn diff(core: &Core, slot: &CompareSlot, index: usize, mode: &str) -> Response {
        get_diff_frame(
            core,
            slot,
            &DecodeSessions::new(),
            &req(
                "d",
                serde_json::json!({ "stream_a_frame_idx": index, "mode": mode }),
            ),
            &AtomicBool::new(false),
        )
    }

    fn first_diff(core: &Core, slot: &CompareSlot) -> Response {
        find_first_diff_frame(
            core,
            slot,
            &req("f", serde_json::json!({})),
            &AtomicBool::new(false),
        )
    }

    fn failure(response: Response) -> (WireErrorCode, String) {
        assert!(!response.ok, "expected a failure: {response:?}");
        let error = response.error.unwrap();
        (error.code, error.message)
    }

    fn set_offset(slot: &CompareSlot, offset: i32) {
        let response = set_manual_offset(slot, &req("o", serde_json::json!({ "offset": offset })));
        assert!(response.ok, "{response:?}");
    }

    /// Exact `destride_luma` model: row `r` is `bytes[r*stride .. r*stride+width]`; the padding
    /// (filled with a sentinel no real pixel uses) never leaks into the output.
    fn strided(width: usize, height: usize, stride: usize) -> (Vec<u8>, Vec<u8>) {
        let pixel = |r: usize, c: usize| ((r * 31 + c * 7) % 200) as u8;
        let mut bytes = vec![0xEE; stride * height];
        let mut tight = Vec::new();
        for r in 0..height {
            for c in 0..width {
                bytes[r * stride + c] = pixel(r, c);
                tight.push(pixel(r, c));
            }
        }
        (bytes, tight)
    }

    #[test]
    fn destride_luma_drops_exactly_the_row_padding() {
        for (width, height, stride) in [(1, 1, 1), (3, 2, 3), (3, 2, 4), (2, 3, 7), (5, 0, 8)] {
            let (bytes, tight) = strided(width, height, stride);
            let out = destride_luma(&bytes, stride, width as u32, height as u32);
            assert_eq!(out, tight, "{width}x{height} stride {stride}");
            assert!(!out.contains(&0xEE));
        }
        // The last row needs only `width` bytes, not a whole stride.
        let (mut bytes, tight) = strided(4, 3, 6);
        bytes.truncate(2 * 6 + 4);
        assert_eq!(destride_luma(&bytes, 6, 4, 3), tight);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]
        #[test]
        fn destride_luma_matches_the_row_model(
            width in 1usize..24,
            height in 0usize..12,
            pad in 0usize..9,
        ) {
            let stride = width + pad;
            let (bytes, tight) = strided(width, height, stride);
            let out = destride_luma(&bytes, stride, width as u32, height as u32);
            prop_assert_eq!(out.len(), width * height);
            prop_assert_eq!(out, tight);
        }
    }

    /// Stream A's index is required before stream B's: with A unindexed and B a non-AV1 stream,
    /// the answer is A's message, and nothing is stored.
    #[test]
    fn create_compare_workspace_reports_the_first_missing_index_and_stores_nothing() {
        let slot = fresh_compare_state();
        let (code, message) = failure(create_compare_workspace(
            &Core::new(),
            &slot,
            &req("c", serde_json::json!({})),
        ));
        assert_eq!(code, WireErrorCode::NotFound);
        assert_eq!(
            message,
            "No units indexed for this stream -- has index_stream run?"
        );

        let core = Core::new();
        let _fixture = open_fixture_bytes(&core, "A", &first_frames(3));
        let response = crate::dispatch(
            &core,
            &req("index_stream", serde_json::json!({"stream": "A"})),
        );
        assert!(response.ok, "{response:?}");
        let (code, message) = failure(create_compare_workspace(
            &core,
            &slot,
            &req("c", serde_json::json!({})),
        ));
        assert_eq!(code, WireErrorCode::NotFound);
        assert_eq!(
            message,
            "No units indexed for this stream -- has index_stream run?"
        );
        assert!(slot.lock().unwrap().is_none());
    }

    /// A new workspace replaces the old one, offset and sync mode included.
    #[test]
    fn create_compare_workspace_replaces_the_previous_workspace() {
        let core = Core::new();
        let slot = fresh_compare_state();
        let stream = first_frames(4);
        workspace_of(&core, &slot, &stream, &stream);
        set_offset(&slot, 2);
        let response = set_sync_mode(&slot, &req("s", serde_json::json!({"mode": "Full"})));
        assert!(response.ok, "{response:?}");

        let summary = workspace_of(&core, &slot, &stream, &first_frames(3));
        assert_eq!(summary["total_frames"], 4);
        assert_eq!(summary["manual_offset"], 0);
        assert_eq!(summary["sync_mode"], "Off");
        let guard = slot.lock().unwrap();
        let workspace = guard.as_ref().unwrap();
        assert_eq!(workspace.manual_offset(), 0);
        assert_eq!(workspace.sync_mode(), SyncMode::Off);
    }

    /// Every workspace command checks its params before looking for a workspace, and without
    /// one answers `NOT_FOUND` with the same message, storing nothing.
    #[test]
    fn workspace_commands_check_params_then_need_a_workspace() {
        let core = Core::new();
        let slot = fresh_compare_state();
        type Call<'a> = (
            &'static str,
            Box<dyn Fn(serde_json::Value) -> Response + 'a>,
        );
        let calls: Vec<Call> = vec![
            (
                "get_aligned_frame",
                Box::new(|p| get_aligned_frame(&slot, &req("x", p))),
            ),
            (
                "set_sync_mode",
                Box::new(|p| set_sync_mode(&slot, &req("x", p))),
            ),
            (
                "set_manual_offset",
                Box::new(|p| set_manual_offset(&slot, &req("x", p))),
            ),
            (
                "get_diff_frame",
                Box::new(|p| {
                    get_diff_frame(
                        &core,
                        &slot,
                        &DecodeSessions::new(),
                        &req("x", p),
                        &AtomicBool::new(false),
                    )
                }),
            ),
        ];
        let good = [
            serde_json::json!({"stream_a_frame_idx": 0}),
            serde_json::json!({"mode": "Playhead"}),
            serde_json::json!({"offset": -3}),
            serde_json::json!({"stream_a_frame_idx": 0, "mode": "signed"}),
        ];
        let bad = [
            vec![
                serde_json::json!({}),
                serde_json::json!({"stream_a_frame_idx": -1}),
                serde_json::json!({"stream_a_frame_idx": "0"}),
            ],
            vec![
                serde_json::json!({"mode": "playhead"}),
                serde_json::json!({"mode": "On"}),
                serde_json::json!({}),
            ],
            vec![
                serde_json::json!({"offset": 2_147_483_648u64}),
                serde_json::json!({"offset": -2_147_483_649i64}),
                serde_json::json!({"offset": 1.5}),
            ],
            vec![
                serde_json::json!({"stream_a_frame_idx": 0, "mode": "Abs"}),
                serde_json::json!({"stream_a_frame_idx": 0}),
                serde_json::json!({"mode": "abs"}),
            ],
        ];
        for (((name, call), good), bad) in calls.iter().zip(good).zip(bad) {
            for params in bad {
                let (code, _) = failure(call(params.clone()));
                assert_eq!(code, WireErrorCode::InvalidData, "{name} {params}");
            }
            assert_eq!(
                failure(call(good)),
                (WireErrorCode::NotFound, NO_WORKSPACE.to_string()),
                "{name}"
            );
        }
        assert_eq!(
            failure(reset_offset(&slot, &req("r", serde_json::json!({})))),
            (WireErrorCode::NotFound, NO_WORKSPACE.to_string())
        );
        assert_eq!(
            failure(first_diff(&core, &slot)),
            (WireErrorCode::NotFound, NO_WORKSPACE.to_string())
        );
        assert!(slot.lock().unwrap().is_none());
    }

    /// Boundary values of the offset round-trip through the wire and the workspace, and
    /// rejected params leave the stored offset and mode alone.
    #[test]
    fn offsets_and_modes_round_trip_and_bad_params_change_nothing() {
        let core = Core::new();
        let slot = fresh_compare_state();
        let stream = first_frames(2);
        workspace_of(&core, &slot, &stream, &stream);
        for offset in [i32::MIN, -1, 0, 1, i32::MAX] {
            let response =
                set_manual_offset(&slot, &req("o", serde_json::json!({ "offset": offset })));
            assert_eq!(response.result.unwrap()["manual_offset"], offset);
            assert_eq!(
                slot.lock().unwrap().as_ref().unwrap().manual_offset(),
                offset
            );
        }
        for (mode, expected) in [
            ("Off", SyncMode::Off),
            ("Full", SyncMode::Full),
            ("Playhead", SyncMode::Playhead),
        ] {
            let response = set_sync_mode(&slot, &req("s", serde_json::json!({ "mode": mode })));
            assert_eq!(response.result.unwrap()["sync_mode"], mode);
            assert_eq!(slot.lock().unwrap().as_ref().unwrap().sync_mode(), expected);
        }
        failure(set_manual_offset(
            &slot,
            &req("o", serde_json::json!({"offset": "7"})),
        ));
        failure(set_sync_mode(
            &slot,
            &req("s", serde_json::json!({"mode": "full"})),
        ));
        let guard = slot.lock().unwrap();
        let workspace = guard.as_ref().unwrap();
        assert_eq!(workspace.manual_offset(), i32::MAX);
        assert_eq!(workspace.sync_mode(), SyncMode::Playhead);
        drop(guard);
        let response = reset_offset(&slot, &req("r", serde_json::json!({})));
        assert_eq!(response.result.unwrap()["manual_offset"], 0);
        assert_eq!(slot.lock().unwrap().as_ref().unwrap().manual_offset(), 0);
    }

    /// Metamorphic: on identical streams, a forward offset `k` shifts the pairing by `k`, and
    /// frames past the end have no partner (`null`, not an error).
    #[test]
    fn a_forward_offset_shifts_the_pairing() {
        let core = Core::new();
        let slot = fresh_compare_state();
        let stream = first_frames(6);
        workspace_of(&core, &slot, &stream, &stream);
        let base: Vec<serde_json::Value> = (0..8).map(|i| aligned(&slot, i)).collect();
        for (i, pair) in base.iter().enumerate().take(6) {
            assert_eq!(
                *pair,
                serde_json::json!({"stream_b_frame_idx": i, "quality": "Exact"})
            );
        }
        let none = serde_json::json!({"stream_b_frame_idx": null, "quality": null});
        assert_eq!(base[6], none);
        for k in 0..4usize {
            set_offset(&slot, k as i32);
            for i in 0..6 {
                let expected = if i + k < 6 {
                    base[i + k].clone()
                } else {
                    none.clone()
                };
                assert_eq!(aligned(&slot, i), expected, "offset {k} frame {i}");
            }
        }
    }

    /// #758 on the wire: an index that does not fit `i32` is not truncated onto a real frame,
    /// an extreme offset neither panics nor wraps, and a negative offset leaves the A frames it
    /// pushes before the start without a partner (null / FRAME_NOT_FOUND / skipped by the scan)
    /// instead of pairing them all with B frame 0.
    #[test]
    fn offsets_and_indices_past_i32_have_no_partner_on_the_wire() {
        let core = Core::new();
        let slot = fresh_compare_state();
        let stream = first_frames(6);
        workspace_of(&core, &slot, &stream, &stream);
        let none = serde_json::json!({"stream_b_frame_idx": null, "quality": null});
        assert_eq!(aligned(&slot, usize::MAX), none);
        assert_eq!(aligned(&slot, (1usize << 32) + 1), none);

        for offset in [i32::MAX, i32::MIN] {
            set_offset(&slot, offset);
            for i in [0usize, 1, 5] {
                assert_eq!(aligned(&slot, i), none, "offset {offset} frame {i}");
            }
            assert_eq!(
                failure(diff(&core, &slot, 1, "abs")),
                (WireErrorCode::FrameNotFound, NO_ALIGNED.to_string())
            );
            assert_eq!(
                first_diff(&core, &slot).result.unwrap(),
                serde_json::json!({"frame_index": null, "total_checked": 0})
            );
        }

        set_offset(&slot, -2);
        assert_eq!(aligned(&slot, 0), none);
        assert_eq!(aligned(&slot, 1), none);
        assert_eq!(
            aligned(&slot, 2),
            serde_json::json!({"stream_b_frame_idx": 0, "quality": "Exact"})
        );
        assert_eq!(
            failure(diff(&core, &slot, 1, "abs")),
            (WireErrorCode::FrameNotFound, NO_ALIGNED.to_string())
        );
        // A0 and A1 are skipped, so the first frame compared is A2 against B0 -- different
        // pictures of the same clip -- and only that one frame was checked.
        assert_eq!(
            first_diff(&core, &slot).result.unwrap(),
            serde_json::json!({"frame_index": 2, "total_checked": 1})
        );
    }

    /// Independent oracle for the half-res heatmap: decode both frames, average each 2x2 block
    /// of `a - b` (or `|a - b|`), compare every cell.
    fn oracle(a: usize, b: usize, signed: bool, stream: &[u8]) -> (u64, u64, Vec<f32>) {
        let fa = decode_bridge::get_decoded_frame_yuv(stream, a).unwrap();
        let fb = decode_bridge::get_decoded_frame_yuv(stream, b).unwrap();
        let (w, h) = (fa.descriptor.width as usize, fa.descriptor.height as usize);
        let luma = |f: &decode_bridge::DecodedYuvFrame, x: usize, y: usize| {
            f.bytes[y * f.descriptor.y_stride + x] as f32
        };
        let (hw, hh) = (w.div_ceil(2), h.div_ceil(2));
        let mut cells = Vec::new();
        for cy in 0..hh {
            for cx in 0..hw {
                let mut sum = 0.0f32;
                let mut count = 0;
                for y in 2 * cy..(2 * cy + 2).min(h) {
                    for x in 2 * cx..(2 * cx + 2).min(w) {
                        let d = luma(&fa, x, y) - luma(&fb, x, y);
                        sum += if signed { d } else { d.abs() };
                        count += 1;
                    }
                }
                cells.push(sum / count as f32);
            }
        }
        (hw as u64, hh as u64, cells)
    }

    fn heatmap_values(result: &serde_json::Value) -> Vec<f32> {
        result["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap() as f32)
            .collect()
    }

    /// Differential and metamorphic: A frame 0 against B frame 1 (offset +1) matches the
    /// oracle in both modes; A frame 1 against B frame 0 (offset -1) is its exact negation in
    /// signed mode and the same in abs mode; min/max are the extremes of the cells.
    #[test]
    fn get_diff_frame_matches_an_independent_heatmap_and_negates_when_swapped() {
        let core = Core::new();
        let slot = fresh_compare_state();
        let stream = first_frames(3);
        workspace_of(&core, &slot, &stream, &stream);

        set_offset(&slot, 1);
        let forward: Vec<serde_json::Value> = ["abs", "signed"]
            .iter()
            .map(|mode| diff(&core, &slot, 0, mode).result.unwrap())
            .collect();
        set_offset(&slot, -1);
        let backward: Vec<serde_json::Value> = ["abs", "signed"]
            .iter()
            .map(|mode| diff(&core, &slot, 1, mode).result.unwrap())
            .collect();

        for (result, signed) in [(&forward[0], false), (&forward[1], true)] {
            let (hw, hh, cells) = oracle(0, 1, signed, &stream);
            assert_eq!(result["heatmap_width"], hw);
            assert_eq!(result["heatmap_height"], hh);
            assert_eq!(result["mode"], if signed { "signed" } else { "abs" });
            let values = heatmap_values(result);
            assert_eq!(values, cells);
            let max = cells.iter().copied().fold(f32::MIN, f32::max);
            let min = cells.iter().copied().fold(f32::MAX, f32::min);
            assert_eq!(result["max_value"].as_f64().unwrap() as f32, max);
            assert_eq!(result["min_value"].as_f64().unwrap() as f32, min);
            assert!(max > 0.0, "frames 0 and 1 differ");
        }
        assert_eq!(heatmap_values(&backward[0]), heatmap_values(&forward[0]));
        let negated: Vec<f32> = heatmap_values(&forward[1]).iter().map(|v| -v).collect();
        assert_eq!(heatmap_values(&backward[1]), negated);
    }

    /// Diff is refused with the workspace's own reason when it is disabled -- for a resolution
    /// mismatch and for low alignment confidence -- even for a frame that does have a partner,
    /// and the scan stops at the first frame with the same answer.
    #[test]
    fn a_disabled_workspace_refuses_diff_with_its_reason() {
        let cases = [
            (
                first_frames(2),
                FIXTURE_194X72.to_vec(),
                "Resolution mismatch: 320x240 vs 194x72 (138% difference)",
            ),
            (
                first_frames(4),
                first_frames(6),
                "Low alignment confidence: PTS Nearest method, 33.3% gaps",
            ),
        ];
        for (a, b, reason) in cases {
            let core = Core::new();
            let slot = fresh_compare_state();
            let summary = workspace_of(&core, &slot, &a, &b);
            assert_eq!(summary["diff_enabled"], false);
            assert_eq!(summary["disable_reason"], reason);
            assert_eq!(aligned(&slot, 0)["stream_b_frame_idx"], 0);
            for mode in ["abs", "signed", "metric"] {
                assert_eq!(
                    failure(diff(&core, &slot, 0, mode)),
                    (WireErrorCode::InvalidData, reason.to_string())
                );
            }
            assert_eq!(
                failure(first_diff(&core, &slot)),
                (WireErrorCode::InvalidData, reason.to_string())
            );
        }
    }

    /// A frame with no partner is a `FRAME_NOT_FOUND` for one diff but only a skipped frame for
    /// the scan, which keeps going: B lacks pts 3, so A frame 3 is skipped and A frame 4 (paired
    /// with B frame 3, which holds the fixture's frame 3) is the first diff, after 4 checks.
    #[test]
    fn the_scan_skips_frames_without_a_partner_and_counts_only_checked_ones() {
        let core = Core::new();
        let slot = fresh_compare_state();
        let a = first_frames(6);
        let b = ivf_with_pts(&[0, 1, 2, 4, 5], &[0, 1, 2, 3, 4]);
        let summary = workspace_of(&core, &slot, &a, &b);
        assert_eq!(summary["diff_enabled"], true);
        assert_eq!(
            aligned(&slot, 3)["stream_b_frame_idx"],
            serde_json::Value::Null
        );
        assert_eq!(
            failure(diff(&core, &slot, 3, "abs")),
            (WireErrorCode::FrameNotFound, NO_ALIGNED.to_string())
        );
        assert_eq!(
            diff(&core, &slot, 2, "abs").result.unwrap()["max_value"],
            0.0
        );
        let response = first_diff(&core, &slot);
        assert_eq!(
            response.result.unwrap(),
            serde_json::json!({"frame_index": 4, "total_checked": 4})
        );

        // Same content, B one frame shorter: the trailing A frame is skipped, nothing differs.
        let core = Core::new();
        let slot = fresh_compare_state();
        let summary = workspace_of(&core, &slot, &first_frames(4), &first_frames(5));
        assert_eq!(summary["total_frames"], 5);
        assert_eq!(
            first_diff(&core, &slot).result.unwrap(),
            serde_json::json!({"frame_index": null, "total_checked": 4})
        );
    }

    /// Error injection: a frame that fails to decode is a `FRAME_NOT_FOUND` carrying the decode
    /// error, and the scan stops there instead of skipping it like a missing partner.
    #[test]
    fn a_decode_failure_is_reported_and_stops_the_scan() {
        let core = Core::new();
        let slot = fresh_compare_state();
        let stream = crate::test_support::stream_with_an_undecodable_frame();
        let summary = workspace_of(&core, &slot, &stream, &stream);
        assert_eq!(summary["total_frames"], 2);
        assert!(diff(&core, &slot, 0, "abs").ok);
        let decode_error = (
            WireErrorCode::FrameNotFound,
            "decode send: Decode failed: Invalid argument".to_string(),
        );
        assert_eq!(failure(diff(&core, &slot, 1, "abs")), decode_error);
        assert_eq!(failure(first_diff(&core, &slot)), decode_error);
    }

    /// The exact-resolution guard: a workspace that considers the pair compatible while the open
    /// streams' sizes differ gets a clean `INVALID_DATA` naming both sizes, not the heatmap's
    /// length assertion.
    #[test]
    fn diff_needs_an_exact_resolution_match_even_when_the_workspace_allows_it() {
        let core = Core::new();
        let slot = fresh_compare_state();
        workspace_of(&core, &slot, &first_frames(2), FIXTURE_194X72);
        // Pair A with itself so the alignment is exact; only the open B stream's size differs.
        let index_a = bitvue_indexer::build_frame_index_map(&core, StreamId::A).unwrap();
        let workspace = CompareWorkspace::new(index_a.clone(), index_a, (320, 240), (320, 240));
        assert!(workspace.is_diff_enabled());
        *slot.lock().unwrap() = Some(workspace);
        let expected = (
            WireErrorCode::InvalidData,
            "diff frame requires an exact resolution match (A=320x240, B=194x72) -- small \
             tolerance-based resolution differences aren't supported by this pass"
                .to_string(),
        );
        assert_eq!(aligned(&slot, 0)["stream_b_frame_idx"], 0);
        assert_eq!(failure(diff(&core, &slot, 0, "abs")), expected);
        assert_eq!(failure(first_diff(&core, &slot)), expected);
    }

    // ---- #832: one decode per packet -------------------------------------------------------

    const AOMENC_TESTSRC2: &[u8] = include_bytes!("../../../test_data/av1_aomenc_testsrc2.ivf");
    const RAV1E_TESTSRC2: &[u8] = include_bytes!("../../../test_data/av1_rav1e_testsrc2.ivf");
    const SVTAV1_TESTSRC2: &[u8] = include_bytes!("../../../test_data/av1_svtav1_testsrc2.ivf");

    /// Packets the real decoder was handed on this thread while `run` ran.
    fn packets_sent<T>(run: impl FnOnce() -> T) -> (T, usize) {
        let before = crate::decode_feed::packets_sent_on_this_thread();
        let out = run();
        (
            out,
            crate::decode_feed::packets_sent_on_this_thread() - before,
        )
    }

    /// The scan as it was before #832, from the from-scratch decode: every A frame in order with
    /// its aligned B frame, both decoded from the stream start, until a pair whose luma differs
    /// anywhere (what "heatmap max > 0" means, see `find_first_diff_frame`). The reply it
    /// would give: the result, or the decode error the scan stops on.
    fn from_scratch_first_diff(
        slot: &CompareSlot,
        a: &[u8],
        b: &[u8],
    ) -> Result<serde_json::Value, String> {
        let total = slot.lock().unwrap().as_ref().unwrap().total_frames();
        let mut checked = 0;
        for i in 0..total {
            let Some(j) = aligned(slot, i)["stream_b_frame_idx"].as_u64() else {
                continue;
            };
            let fa = decode_bridge::get_decoded_frame_yuv(a, i)?;
            let fb = decode_bridge::get_decoded_frame_yuv(b, j as usize)?;
            checked += 1;
            let y = |f: &decode_bridge::DecodedYuvFrame| f.bytes[..f.descriptor.y_len].to_vec();
            if y(&fa) != y(&fb) {
                return Ok(serde_json::json!({"frame_index": i, "total_checked": checked}));
            }
        }
        Ok(serde_json::json!({"frame_index": null, "total_checked": checked}))
    }

    /// The scan's reply as `from_scratch_first_diff`'s shape.
    fn scan_reply(core: &Core, slot: &CompareSlot) -> Result<serde_json::Value, String> {
        let response = first_diff(core, slot);
        match response.result {
            Some(result) => Ok(result),
            None => {
                let error = response.error.unwrap();
                assert_eq!(
                    error.code,
                    WireErrorCode::FrameNotFound,
                    "{}",
                    error.message
                );
                Err(error.message)
            }
        }
    }

    /// Regression (#832), restored to the whole fixture now that #827 had to cut it to 10
    /// packets: identical A/B streams, all 250 frames checked, no diff -- and each stream's
    /// packets are decoded exactly once (2n packets in all; decoding every pair from the stream
    /// start took n(n+1) = 62 750). The time bound is ~50x a debug build's run and far below the
    /// 100-350 s the quadratic scan took (#832's measurement).
    #[test]
    fn find_first_diff_frame_ab_identical_streams_finds_no_diff() {
        let core = Core::new();
        let compare_state = fresh_compare_state();
        let summary = workspace_of(&core, &compare_state, AV1_IVF_FIXTURE, AV1_IVF_FIXTURE);
        let frames = summary["total_frames"].as_u64().unwrap() as usize;
        assert_eq!(frames, 250);

        let started = std::time::Instant::now();
        let (response, sent) = packets_sent(|| {
            find_first_diff_frame(
                &core,
                &compare_state,
                &Request {
                    id: 541,
                    method: "find_first_diff_frame_ab".to_string(),
                    params: serde_json::json!({}),
                },
                &AtomicBool::new(false),
            )
        });
        assert!(
            started.elapsed() < std::time::Duration::from_secs(60),
            "{:?}",
            started.elapsed()
        );
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert!(
            result["frame_index"].is_null(),
            "identical A/B streams must report no diff frame: {result:?}"
        );
        assert_eq!(result["total_checked"], frames);
        assert_eq!(sent, 2 * frames);
    }

    /// Complexity (#832): over stream lengths 1 (a single-frame stream), 2, 5 and 12, a scan
    /// that checks every pair hands the decoder exactly 2n packets -- linear, where the
    /// per-pair from-scratch decode handed it n(n+1).
    #[test]
    fn the_scan_decodes_each_packet_of_each_stream_once() {
        for n in [1, 2, 5, 12] {
            let core = Core::new();
            let slot = fresh_compare_state();
            let stream = first_frames(n);
            workspace_of(&core, &slot, &stream, &stream);
            let (reply, sent) = packets_sent(|| scan_reply(&core, &slot));
            assert_eq!(
                reply.unwrap(),
                serde_json::json!({"frame_index": null, "total_checked": n})
            );
            assert_eq!(sent, 2 * n, "n = {n}");
        }
    }

    /// Differential vs the from-scratch scan on real clips, over manual offsets that leave both
    /// streams' ends unpaired (-3, 9), pair a frame with itself (0, the only no-diff case), pair
    /// neighbours (+1, -1: the first frame differs) and pair only the last frame (`len - 1`).
    /// `194x72` has hidden frames and `show_existing_frame` packets, whose pictures repeat earlier
    /// ones -- the scan must not mistake the repeat for a missing decode.
    #[test]
    fn the_scan_answers_like_the_from_scratch_scan_on_every_offset() {
        for (name, clip) in [("194x72", FIXTURE_194X72), ("aomenc", AOMENC_TESTSRC2)] {
            let core = Core::new();
            let slot = fresh_compare_state();
            let len = workspace_of(&core, &slot, clip, clip)["total_frames"]
                .as_u64()
                .unwrap() as i32;
            for offset in [-3, -1, 0, 1, len - 1, 9] {
                set_offset(&slot, offset);
                let expected = from_scratch_first_diff(&slot, clip, clip);
                assert_eq!(scan_reply(&core, &slot), expected, "{name} offset {offset}");
                if offset == 0 {
                    assert_eq!(expected.unwrap()["frame_index"], serde_json::Value::Null);
                }
            }
        }
    }

    /// Metamorphic: the same source encoded by three encoders (320x240 `testsrc2`, 12 frames)
    /// differs from frame 0 on, whichever stream is A -- swapping A and B gives the same reply,
    /// which is the from-scratch scan's; and a stream against itself has no diff.
    #[test]
    fn swapping_the_streams_gives_the_same_first_diff() {
        let clips = [AOMENC_TESTSRC2, RAV1E_TESTSRC2, SVTAV1_TESTSRC2];
        for (i, a) in clips.iter().enumerate() {
            for (j, b) in clips.iter().enumerate() {
                let core = Core::new();
                let slot = fresh_compare_state();
                workspace_of(&core, &slot, a, b);
                let reply = scan_reply(&core, &slot).unwrap();
                assert_eq!(Ok(reply.clone()), from_scratch_first_diff(&slot, a, b));
                let frame = if i == j {
                    serde_json::Value::Null
                } else {
                    0.into()
                };
                assert_eq!(reply["frame_index"], frame, "{i} vs {j}");

                let core = Core::new();
                let swapped = fresh_compare_state();
                workspace_of(&core, &swapped, b, a);
                assert_eq!(scan_reply(&core, &swapped).unwrap(), reply, "{j} vs {i}");
            }
        }
    }

    /// Error injection: stream B's packet 3 cut to half its bytes (a truncated stream mid-compare).
    /// The scan stops on the same decode error at the same pair as the from-scratch scan, after
    /// decoding no packet past the broken one.
    #[test]
    fn a_truncated_packet_in_b_stops_the_scan_with_the_from_scratch_error() {
        let (_hdr, packets) = bitvue_av1_codec::ivf::parse_ivf_frames(AV1_IVF_FIXTURE).unwrap();
        let mut chunks: Vec<&[u8]> = packets[..6].iter().map(|p| p.data.as_slice()).collect();
        let half = packets[3].data.len() / 2;
        chunks[3] = &packets[3].data[..half];
        let broken = crate::test_support::ivf_of_chunks(&chunks);
        let core = Core::new();
        let slot = fresh_compare_state();
        workspace_of(&core, &slot, &first_frames(6), &broken);
        let expected = from_scratch_first_diff(&slot, &first_frames(6), &broken);
        let message = expected.clone().unwrap_err();
        assert!(message.starts_with("decode"), "{message}");
        let (reply, sent) = packets_sent(|| scan_reply(&core, &slot));
        assert_eq!(reply, expected);
        // A: packets 0..=3; B: packets 0..=3, the last one refused.
        assert_eq!(sent, 8);
    }

    /// `get_diff_frame` continues the data plane's sessions: stepping A frame 0..n (offset +1, so
    /// B is one ahead) costs one decode per packet of each stream, every heatmap equal to the
    /// independent oracle's; a step back (frame 2 after the last) restarts and is still exact.
    #[test]
    fn stepping_get_diff_frame_continues_the_shared_sessions() {
        let core = Core::new();
        let slot = fresh_compare_state();
        let stream = first_frames(8);
        workspace_of(&core, &slot, &stream, &stream);
        set_offset(&slot, 1);
        let sessions = DecodeSessions::new();
        let step = |index: usize| {
            get_diff_frame(
                &core,
                &slot,
                &sessions,
                &req(
                    "d",
                    serde_json::json!({ "stream_a_frame_idx": index, "mode": "abs" }),
                ),
                &AtomicBool::new(false),
            )
            .result
            .unwrap()
        };
        let (heatmaps, sent) = packets_sent(|| (0..7).map(step).collect::<Vec<_>>());
        // A: frames 0..=6 (7 packets); B: frames 1..=7 (8 packets).
        assert_eq!(sent, 7 + 8);
        for (i, heatmap) in heatmaps.iter().enumerate() {
            assert_eq!(
                heatmap_values(heatmap),
                oracle(i, i + 1, false, &stream).2,
                "{i}"
            );
        }
        let (back, sent) = packets_sent(|| step(2));
        assert_eq!(heatmap_values(&back), oracle(2, 3, false, &stream).2);
        assert_eq!(sent, 3 + 4);
    }

    /// A cancelled `get_diff_frame` is `CANCELLED`, before any decode.
    #[test]
    fn a_cancelled_get_diff_frame_is_cancelled() {
        let core = Core::new();
        let slot = fresh_compare_state();
        let stream = first_frames(2);
        workspace_of(&core, &slot, &stream, &stream);
        let (response, sent) = packets_sent(|| {
            get_diff_frame(
                &core,
                &slot,
                &DecodeSessions::new(),
                &req(
                    "d",
                    serde_json::json!({ "stream_a_frame_idx": 1, "mode": "abs" }),
                ),
                &AtomicBool::new(true),
            )
        });
        assert_eq!(
            failure(response),
            (WireErrorCode::Cancelled, "cancelled".to_string())
        );
        assert_eq!(sent, 0);
    }

    /// A stream reopened with other bytes between two diffs is decoded afresh, not continued:
    /// the second diff is the new pair's, from the start of the new stream.
    #[test]
    fn a_reopened_stream_restarts_its_session() {
        let core = Core::new();
        let slot = fresh_compare_state();
        workspace_of(&core, &slot, AOMENC_TESTSRC2, AOMENC_TESTSRC2);
        let sessions = DecodeSessions::new();
        let at = |index: usize| {
            get_diff_frame(
                &core,
                &slot,
                &sessions,
                &req(
                    "d",
                    serde_json::json!({ "stream_a_frame_idx": index, "mode": "abs" }),
                ),
                &AtomicBool::new(false),
            )
            .result
            .unwrap()["max_value"]
                .clone()
        };
        let reopen_b = |bytes: &[u8]| {
            let _fixture = open_fixture_bytes(&core, "B", bytes);
            let response = crate::dispatch(
                &core,
                &req("index_stream", serde_json::json!({ "stream": "B" })),
            );
            assert!(response.ok, "{response:?}");
        };
        assert_eq!(at(3), 0.0);
        reopen_b(RAV1E_TESTSRC2);
        assert!(at(4).as_f64().unwrap() > 0.0);
        reopen_b(AOMENC_TESTSRC2);
        assert_eq!(at(5), 0.0);
    }
}
